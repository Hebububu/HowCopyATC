//! Airport data (OurAirports, public domain) for the airports given with `--airport`:
//! station names for the Whisper hint, and the real runways to correct misheard ones
//! ("THREE THREE" at Gimpo is 32R, there is no runway 33).

use std::collections::HashMap;
use std::sync::RwLock;

use crate::atc::{Kind, Slot};

const DATA: &str = include_str!("../data/airports.txt");

#[derive(Clone, Debug)]
pub struct Airport {
    pub icao: String,
    pub name: String,
    pub city: String,
    pub runways: Vec<String>,
}

impl Airport {
    pub fn lookup(icao: &str) -> Option<Self> {
        DATA.lines().filter(|l| !l.starts_with('#')).find_map(|l| {
            let mut f = l.split('|');
            let code = f.next()?;
            if !code.eq_ignore_ascii_case(icao) {
                return None;
            }
            Some(Self {
                icao: code.to_string(),
                name: f.next()?.to_string(),
                city: f.next()?.to_string(),
                runways: f.next()?.split_whitespace().map(str::to_string).collect(),
            })
        })
    }

    /// The word a controller uses for the station: "Seoul Gimpo International Airport" -> "Gimpo".
    pub fn station(&self) -> String {
        const GENERIC: &[&str] = &["international", "intl", "airport", "air", "base", "regional", "municipal", "/"];
        let words: Vec<&str> = self
            .name
            .split_whitespace()
            .filter(|w| !GENERIC.contains(&w.to_lowercase().as_str()))
            .collect();
        let without_city: Vec<&str> = words.iter().copied().filter(|w| !w.eq_ignore_ascii_case(&self.city)).collect();
        let pick = if without_city.is_empty() { &words } else { &without_city };
        pick.first().map(|w| w.to_string()).unwrap_or_else(|| self.city.clone())
    }
}

/// Corrects runway items against the runways of the given airports, preferring the runway
/// heard most often this session.
pub struct RunwayFixer {
    runways: Vec<String>,
    seen: RwLock<HashMap<String, u32>>,
}

fn split(code: &str) -> (String, String) {
    let digits: String = code.chars().filter(char::is_ascii_digit).collect();
    let side: String = code.chars().filter(char::is_ascii_alphabetic).collect();
    (digits, side)
}

fn digit_distance(a: &str, b: &str) -> usize {
    if a.len() != b.len() {
        return usize::MAX;
    }
    a.chars().zip(b.chars()).filter(|(x, y)| x != y).count()
}

impl RunwayFixer {
    pub fn new(airports: &[Airport]) -> Self {
        let mut runways: Vec<String> = airports.iter().flat_map(|a| a.runways.iter().cloned()).collect();
        runways.sort();
        runways.dedup();
        Self { runways, seen: RwLock::new(HashMap::new()) }
    }

    pub fn is_empty(&self) -> bool {
        self.runways.is_empty()
    }

    fn seen(&self, rwy: &str) -> u32 {
        self.seen.read().ok().and_then(|s| s.get(rwy).copied()).unwrap_or(0)
    }

    /// The real runway for a heard code, whether it was changed, and whether it is certain.
    /// `None` if nothing fits.
    fn resolve(&self, heard: &str) -> Option<(String, bool, bool)> {
        if self.runways.iter().any(|r| r == heard) {
            return Some((heard.to_string(), false, true));
        }
        let (hd, hs) = split(heard);
        // Candidates: same number with a side added, or one digit off ("33" for "32").
        let mut cands: Vec<(&String, u32)> = self
            .runways
            .iter()
            .filter_map(|r| {
                let (rd, rs) = split(r);
                let d = digit_distance(&hd, &rd);
                let side_ok = hs.is_empty() || hs == rs;
                let score = match d {
                    0 if side_ok => 3,
                    0 => 2, // right number, side misheard
                    1 if side_ok => 1,
                    _ => return None,
                };
                Some((r, score))
            })
            .collect();
        let best = cands.iter().map(|c| c.1).max()?;
        cands.retain(|c| c.1 == best);
        cands.sort_by_key(|c| std::cmp::Reverse(self.seen(c.0)));
        let top = cands[0].0;
        // A tie with nothing to choose by: if the candidates share their number (32L / 32R),
        // the number at least is known.
        if cands.len() > 1 && self.seen(cands[1].0) == self.seen(top) {
            let number = split(top).0;
            if cands.iter().all(|c| split(c.0).0 == number) {
                return Some((number.clone(), number != heard, false));
            }
            return None;
        }
        Some((top.clone(), true, true))
    }

    /// Fix runway values in place (runway, holding point, hold short, crossing).
    pub fn fix(&self, slots: &mut [Slot]) {
        if self.is_empty() {
            return;
        }
        for s in slots.iter_mut() {
            let (prefix, code) = match s.kind {
                Kind::Runway => ("", s.value.clone()),
                Kind::HoldingPoint | Kind::HoldShort | Kind::Cross if s.value.starts_with("RWY ") => ("RWY ", s.value[4..].to_string()),
                _ => continue,
            };
            match self.resolve(&code) {
                Some((rwy, changed, certain)) => {
                    if certain && let Ok(mut seen) = self.seen.write() {
                        *seen.entry(rwy.clone()).or_default() += 1;
                    }
                    s.value = format!("{prefix}{rwy}");
                    s.ok = certain;
                    s.fixed |= changed;
                }
                None => s.ok = false,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atc::extract;

    fn fixer(icao: &str) -> RunwayFixer {
        RunwayFixer::new(&[Airport::lookup(icao).unwrap()])
    }

    fn rwys(f: &RunwayFixer, text: &str) -> Vec<String> {
        let mut slots = extract(text);
        f.fix(&mut slots);
        slots.iter().map(|s| format!("{}{}", s.label(), if s.fixed { "*" } else { "" })).collect()
    }

    #[test]
    fn lookup_and_station() {
        let a = Airport::lookup("RKSS").unwrap();
        assert_eq!(a.runways, ["14L", "14R", "32L", "32R"]);
        assert_eq!(a.station(), "Gimpo");
        assert_eq!(Airport::lookup("RKPC").unwrap().station(), "Jeju");
        assert_eq!(Airport::lookup("RJAA").unwrap().station(), "Narita");
    }

    #[test]
    fn gimpo_misheard_runways() {
        let f = fixer("RKSS");
        assert_eq!(rwys(&f, "runway three two right cleared for takeoff"), ["RWY 32R"]);
        // "THREE THREE" after 32R was heard: the session's runway wins.
        assert_eq!(rwys(&f, "STARTUP IS APPROVED FOR RUNWAY THREE THREE"), ["RWY 32R*"]);
        assert_eq!(rwys(&f, "taxi to holding point runway 33R"), ["HP RWY 32R*"]);
        assert_eq!(rwys(&f, "line up runway 32"), ["RWY 32R*"]);
    }

    #[test]
    fn undecided_without_history() {
        let f = fixer("RKSS");
        // 33 could be 32L or 32R, nothing heard yet: the number is fixed, the side is not.
        assert_eq!(rwys(&f, "runway three three"), ["RWY 32 (check)*"]);
        // "two right" at JFK could be 22R or 04R (both one digit from 02R).
        let f = fixer("KJFK");
        assert_eq!(rwys(&f, "runway 2 right"), ["RWY 02R (check)"]);
    }
}
