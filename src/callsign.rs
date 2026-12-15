//! Callsign resolution.
//!
//! Whisper gets the flight number of a callsign right far more often than the airline name
//! ("AUSHANA / ASIAN AIR / AUSTRIAN EIGHT NINER FIVE ONE" were all Asiana 8951). So the number
//! is the key: it is matched against callsigns we know (our own, the VATSIM pilots around the
//! airport, or a manual list), and only without such a list does the spoken airline name decide.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use serde::Serialize;

/// ICAO airline code and radio telephony, for airlines commonly heard around Korea on VATSIM.
pub const AIRLINES: &[(&str, &str)] = &[
    // Korea
    ("KAL", "KOREAN AIR"),
    ("AAR", "ASIANA"),
    ("JJA", "JEJU AIR"),
    ("JNA", "JIN AIR"),
    ("TWB", "TEEWAY"),
    ("ABL", "AIR BUSAN"),
    ("ASV", "AIR SEOUL"),
    ("ESR", "EASTAR"),
    ("APZ", "AIR PREMIA"),
    // Japan
    ("JAL", "JAPAN AIR"),
    ("ANA", "ALL NIPPON"),
    ("APJ", "AIR PEACH"),
    ("JJP", "ORANGE LINER"),
    ("SKY", "SKYMARK"),
    // China, Hong Kong, Taiwan
    ("CCA", "AIR CHINA"),
    ("CES", "CHINA EASTERN"),
    ("CSN", "CHINA SOUTHERN"),
    ("CHH", "HAINAN"),
    ("CSZ", "SHENZHEN AIR"),
    ("CDG", "SHANDONG"),
    ("CQH", "AIR SPRING"),
    ("CXA", "XIAMEN AIR"),
    ("CPA", "CATHAY"),
    ("HKE", "HONGKONG SHUTTLE"),
    ("CAL", "DYNASTY"),
    ("EVA", "EVA"),
    ("TTW", "SMART CAT"),
    ("SJX", "STARWALKER"),
    // Southeast Asia, Oceania
    ("SIA", "SINGAPORE"),
    ("TGW", "SCOOTER"),
    ("THA", "THAI"),
    ("VJC", "VIETJET"),
    ("HVN", "VIETNAM AIRLINES"),
    ("PAL", "PHILIPPINE"),
    ("CEB", "CEBU"),
    ("AXM", "RED CAP"),
    ("MAS", "MALAYSIAN"),
    ("GIA", "INDONESIA"),
    ("QFA", "QANTAS"),
    ("ANZ", "NEW ZEALAND"),
    ("MGL", "MONGOL AIR"),
    // Middle East, Europe, Americas
    ("UAE", "EMIRATES"),
    ("QTR", "QATARI"),
    ("ETD", "ETIHAD"),
    ("THY", "TURKISH"),
    ("AFR", "AIRFRANS"),
    ("DLH", "LUFTHANSA"),
    ("BAW", "SPEEDBIRD"),
    ("KLM", "KLM"),
    ("FIN", "FINNAIR"),
    ("AUA", "AUSTRIAN"),
    ("SWR", "SWISS"),
    ("UAL", "UNITED"),
    ("DAL", "DELTA"),
    ("AAL", "AMERICAN"),
    ("ACA", "AIR CANADA"),
    // Cargo
    ("FDX", "FEDEX"),
    ("UPS", "UPS"),
    ("PAC", "POLAR"),
    ("GTI", "GIANT"),
    ("CKS", "CONNIE"),
];

/// Ways Whisper has written these telephonies on Korean VATSIM audio (Gimpo tower recording).
const ALIASES: &[(&str, &[&str])] = &[
    // "austrian" too: Korean-accented "Asiana" often comes out that way. Ties go to Korean carriers,
    // so a real Austrian is still Austrian away from Korean airports only if nothing Korean fits.
    ("AAR", &["asian", "asana", "aushana", "arisana", "ashana", "asianair", "asiana air", "asean", "agiana", "aseana", "austrian"]),
    ("KAL", &["korean", "korea", "koreanair"]),
    ("JJA", &["jejuair", "jejuer"]),
    ("JNA", &["jinair", "jinner", "jin"]),
    ("TWB", &["tway", "tee way", "t way", "teeway"]),
    ("ABL", &["airbusan", "albusan", "airbussan", "airbrussan", "air busan"]),
    ("ASV", &["airseoul", "air seoul"]),
    ("ESR", &["eastarjet", "eastar jet", "easter", "eastern jet"]),
    ("PAL", &["philippines"]),
];

/// Korean carriers win close calls: this is a Korea-focused tool.
const HOME: &[&str] = &["KAL", "AAR", "JJA", "JNA", "TWB", "ABL", "ASV", "ESR", "APZ"];
const HOME_BONUS: f64 = 0.03;

/// A rough sound-alike key: similar consonants merged, vowels after the first letter and 'h'
/// dropped, repeats collapsed. "aushana" and "asiana" both become "asn".
pub(crate) fn skeleton(s: &str) -> String {
    let s = letters(s).replace("ph", "f");
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        let m = match c {
            'c' | 'k' | 'q' | 'g' => 'k',
            'z' | 'x' => 's',
            'v' | 'f' => 'f',
            'd' => 't',
            'b' => 'p',
            'j' => 'j',
            'a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'w' | 'h' if i > 0 => continue,
            other => other,
        };
        if !out.ends_with(m) {
            out.push(m);
        }
    }
    out
}

/// Similarity of a heard name to a telephony: spelling or sound, whichever is closer.
pub(crate) fn name_similarity(heard: &str, telephony: &str) -> f64 {
    let (h, t) = (letters(heard), letters(telephony));
    if h.is_empty() || t.is_empty() {
        return 0.0;
    }
    let spelled = strsim::jaro_winkler(&h, &t);
    let (hs, ts) = (skeleton(&h), skeleton(&t));
    // Sound keys are short, so only trust them when there is something to compare.
    // Sound keys are loose, so they only count when the spelling is already in the same area
    // ("center" must not become GIANT or UNITED).
    let sounded = if hs.len() >= 3 && ts.len() >= 3 && spelled >= 0.7 { strsim::jaro_winkler(&hs, &ts) * 0.95 } else { 0.0 };
    spelled.max(sounded)
}

/// Best similarity of a heard name to an airline, over its telephony and aliases.
fn airline_similarity(heard: &str, icao: &str, telephony: &str) -> f64 {
    let aliases = ALIASES.iter().find(|(c, _)| *c == icao).map(|(_, a)| *a).unwrap_or(&[]);
    std::iter::once(telephony).chain(aliases.iter().copied()).map(|t| name_similarity(heard, t)).fold(0.0, f64::max)
}

fn telephony(icao: &str) -> Option<&'static str> {
    AIRLINES.iter().find(|(c, _)| c.eq_ignore_ascii_case(icao)).map(|(_, t)| *t)
}

pub(crate) fn letters(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphabetic()).collect::<String>().to_lowercase()
}

/// A callsign we know exists, e.g. AAR8951 = "ASIANA 8951".
#[derive(Debug, Clone, PartialEq)]
pub struct Known {
    pub code: String,
    pub airline: String,
    pub number: String,
    pub telephony: String,
}

impl Known {
    /// Parse "AAR8951" (ICAO) or "Asiana 8951" / "Air Busan 8011" (spoken).
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let compact: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        let split = compact.find(|c: char| c.is_ascii_digit())?;
        let (head, number) = compact.split_at(split);
        let number: String = number.chars().filter(char::is_ascii_digit).collect();
        if number.is_empty() {
            return None;
        }
        if head.len() == 3 && head.chars().all(|c| c.is_ascii_alphabetic()) && !s.contains(' ') {
            let airline = head.to_uppercase();
            let telephony = telephony(&airline).unwrap_or(&airline).to_string();
            return Some(Self { code: format!("{airline}{number}"), airline, number, telephony });
        }
        // Spoken form: look the name up in the table.
        let name = letters(head);
        let (airline, tel) = AIRLINES.iter().find(|(_, t)| letters(t) == name)?;
        Some(Self { code: format!("{airline}{number}"), airline: airline.to_string(), number, telephony: tel.to_string() })
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Hit {
    /// ICAO callsign, e.g. AAR8951.
    pub code: String,
    /// How to say it, e.g. "ASIANA 8951".
    pub spoken: String,
    /// What the transcript had, e.g. "aushana 8951".
    pub heard: String,
    /// This is our own callsign.
    pub own: bool,
    /// The airline name in the transcript differed from the resolved one.
    pub fixed: bool,
    /// Byte range of the heard callsign in the normalized text, for highlighting.
    #[serde(skip)]
    pub span: (usize, usize),
}

impl Hit {
    pub fn label(&self) -> String {
        let s = format!("{} ({})", self.code, title_case(&self.spoken));
        let s = if self.fixed { format!("{s} [fixed]") } else { s };
        if self.own { format!("*** YOU {s} ***") } else { s }
    }
}

fn title_case(s: &str) -> String {
    s.split_whitespace()
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) if w.chars().all(|x| x.is_ascii_alphabetic()) => {
                    f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase()
                }
                _ => w.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Words before a number that mean it is not a flight number.
const NOT_CALLSIGN: &[&str] = &[
    "squawk", "qnh", "level", "fl", "runway", "heading", "decimal", "point", "frequency", "knots",
    "altimeter", "information", "speed", "maintain", "climb", "descend", "wind", "spot", "gate", "stand",
    "feet", "to", "at", "via", "and", "is", "of", "contact",
];
/// Words after a number that mean it is not a flight number.
const NOT_CALLSIGN_AFTER: &[&str] = &["decimal", "point", "knots", "feet", "left", "right", "degrees", "miles"];

/// Radio filler that is never part of an airline name; left in, "and for 119" looks like "SINGAPORE".
const FILLER: &[&str] = &[
    "a", "an", "the", "and", "for", "by", "is", "to", "in", "on", "at", "of", "with", "this", "that", "you",
    "hi", "hello", "good", "morning", "afternoon", "evening", "day", "night", "roger", "affirm", "negative",
    "say", "again", "confirm", "ready", "request", "station", "stations", "all", "thank", "thanks", "sir",
    "tower", "ground", "delivery", "approach", "departure", "radar", "control", "gimpo", "kimpo",
    "incheon", "now", "then", "please", "copy", "copied", "check", "uh", "er", "um",
    // ATC words that often sit right before a number
    "center", "centre", "right", "left", "final", "short", "south", "north", "east", "west", "runway", "taxi",
    "via", "hold", "holding", "point", "line", "up", "wait", "cleared", "clear", "contact", "frequency",
    "information", "squawk", "push", "pushback", "start", "startup", "approved", "expect", "arrival",
    "traffic", "follow", "behind", "position", "apron", "continue", "descending", "climbing", "maintain",
    "coordinator", "coordination", "standby",
    // Phonetic alphabet (not "delta", which is also an airline)
    "alpha", "bravo", "charlie", "echo", "foxtrot", "golf", "hotel", "india", "juliett", "juliet", "kilo",
    "lima", "mike", "november", "oscar", "papa", "quebec", "romeo", "sierra", "tango", "uniform", "victor",
    "whiskey", "xray", "yankee", "zulu",
];

const NAME_MATCH: f64 = 0.85;
/// A name this close is trusted enough to remember its flight number for the session.
const STRONG: f64 = 0.92;

pub struct Resolver {
    own: Option<Known>,
    others: Arc<RwLock<Vec<Known>>>,
    /// Votes per flight number for the airline heard clearly with it this session, so a later
    /// "hi shannon 8951" is still Asiana 8951. Voting keeps one odd "lufthansa 1432" from
    /// taking over a number that was "asiana 1432" five times.
    learned: RwLock<HashMap<String, HashMap<String, u32>>>,
}

impl Resolver {
    pub fn new(own: Option<Known>, others: Vec<Known>) -> Self {
        Self { own, others: Arc::new(RwLock::new(others)), learned: RwLock::new(HashMap::new()) }
    }

    /// Shared list that a background thread can refresh (VATSIM pilots).
    pub fn others(&self) -> Arc<RwLock<Vec<Known>>> {
        self.others.clone()
    }

    /// Find callsigns in already normalized text (see `atc::normalize`).
    pub fn resolve(&self, normalized: &str) -> Vec<Hit> {
        // Keep '.' inside tokens so "125.15" stays one (non-callsign) token.
        let tokens: Vec<&str> = normalized
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '\'' && c != '.')
            .map(|t| t.trim_matches('.'))
            .filter(|t| !t.is_empty())
            .collect();
        let others = self.others.read().map(|o| o.clone()).unwrap_or_default();
        let mut hits: Vec<Hit> = Vec::new();

        for (i, tok) in tokens.iter().enumerate() {
            if !(2..=5).contains(&tok.len()) || !tok.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let prev = if i > 0 { tokens[i - 1] } else { "" };
            let next = tokens.get(i + 1).copied().unwrap_or("");
            if NOT_CALLSIGN.contains(&prev) || NOT_CALLSIGN_AFTER.contains(&next) {
                continue;
            }
            // The words right before the number (up to three, stopping at filler or another number),
            // tried as one squashed name each: "asian air" -> "asianair".
            let mut words: Vec<&str> = Vec::new();
            for w in tokens[..i].iter().rev().take(3) {
                if FILLER.contains(w) || !w.chars().all(|c| c.is_ascii_alphabetic()) {
                    break;
                }
                words.insert(0, w);
            }
            let names: Vec<String> = (1..=words.len())
                .map(|n| words[words.len() - n..].concat())
                .filter(|s| s.len() >= 3)
                .collect();
            let heard = format!("{} {}", tokens[i.saturating_sub(2)..i].join(" "), tok).trim().to_string();
            let offset = |t: &str| t.as_ptr() as usize - normalized.as_ptr() as usize;
            let span = (offset(words.first().copied().unwrap_or(tok)), offset(tok) + tok.len());
            let sim = |k: &Known| names.iter().map(|n| airline_similarity(n, &k.airline, &k.telephony)).fold(0.0, f64::max);
            // "fixed" = the transcript did not spell this airline's telephony.
            let make = |k: &Known, own: bool, _s: f64| Hit {
                code: k.code.clone(),
                spoken: format!("{} {}", k.telephony, k.number),
                heard: heard.clone(),
                own,
                fixed: !names.iter().any(|n| *n == letters(&k.telephony)),
                span,
            };
            let known_for = |code: &str| Known {
                code: format!("{code}{tok}"),
                airline: code.to_string(),
                number: tok.to_string(),
                telephony: telephony(code).unwrap_or(code).to_string(),
            };
            // Best airline by name, from the table.
            let best = AIRLINES
                .iter()
                .map(|(code, _)| {
                    let k = known_for(code);
                    let s = sim(&k);
                    (k, s, s + if HOME.contains(code) { HOME_BONUS } else { 0.0 })
                })
                .max_by(|a, b| a.2.total_cmp(&b.2))
                .filter(|(_, s, _)| *s >= NAME_MATCH);
            // Most-voted airline for this number so far (ties: Korean carriers first).
            let remembered = self.learned.read().ok().and_then(|l| {
                l.get(*tok).and_then(|votes| {
                    votes
                        .iter()
                        .max_by_key(|(code, n)| (**n, HOME.contains(&code.as_str())))
                        .map(|(code, _)| known_for(code))
                })
            });

            // Our own number with one digit wrong ("KOREANAIR 127" / "1227" for KAL1277): ours,
            // if the airline name matches ours and no listed aircraft has that number.
            let near_own = self.own.as_ref().filter(|o| {
                tok.len() >= 3
                    && strsim::levenshtein(tok, &o.number) == 1
                    && !others.iter().any(|k| k.number == *tok)
                    && best.as_ref().is_some_and(|(k, _, _)| k.airline == o.airline)
            });

            let hit = if let Some(own) = self.own.as_ref().filter(|o| o.number == *tok) {
                Some(make(own, true, sim(own)))
            } else if let Some(own) = near_own {
                Some(Hit { fixed: true, ..make(own, true, sim(own)) })
            } else if let Some(k) = others.iter().filter(|k| k.number == *tok).max_by(|a, b| sim(a).total_cmp(&sim(b))) {
                Some(make(k, false, sim(k)))
            } else if let Some((k, s, _)) = best.as_ref().filter(|(_, s, _)| *s >= STRONG) {
                // A clear airline name wins, and votes for that number.
                if let Ok(mut l) = self.learned.write() {
                    *l.entry(k.number.clone()).or_default().entry(k.airline.clone()).or_default() += 1;
                }
                Some(make(k, false, *s))
            } else if let Some(k) = remembered {
                Some(make(&k, false, sim(&k)))
            } else {
                best.map(|(k, s, _)| make(&k, false, s))
            };
            if let Some(h) = hit
                && !hits.iter().any(|x| x.code == h.code)
            {
                hits.push(h);
            }
        }
        hits
    }
}

/// Fill `others` with the VATSIM pilots flying from or to `airports` (first download waits),
/// then keep it fresh every minute in the background.
pub fn spawn_vatsim_feed(airports: Vec<String>, others: Arc<RwLock<Vec<Known>>>) {
    let update = move |airports: &[String], others: &RwLock<Vec<Known>>, report: bool| match fetch_vatsim(airports) {
        Ok(mut list) => {
            list.sort_by(|a, b| a.code.cmp(&b.code));
            list.dedup_by(|a, b| a.code == b.code);
            if report {
                let codes: Vec<&str> = list.iter().map(|k| k.code.as_str()).collect();
                eprintln!("VATSIM: {} pilots to/from {}: {}", list.len(), airports.join(","), codes.join(" "));
            }
            if let Ok(mut o) = others.write() {
                o.extend(list);
                o.sort_by(|a, b| a.code.cmp(&b.code));
                o.dedup_by(|a, b| a.code == b.code);
            }
        }
        Err(e) => eprintln!("VATSIM data feed failed: {e:#}"),
    };
    update(&airports, &others, true);
    std::thread::Builder::new()
        .name("vatsim".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_secs(60));
            update(&airports, &others, false);
        })
        .expect("spawn vatsim thread");
}

fn fetch_vatsim(airports: &[String]) -> anyhow::Result<Vec<Known>> {
    use ureq::tls::{TlsConfig, TlsProvider};
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).build())
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .into();
    let data: serde_json::Value = agent
        .get("https://data.vatsim.net/v3/vatsim-data.json")
        .call()?
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_json()?;
    let mut list = Vec::new();
    for p in data["pilots"].as_array().into_iter().flatten() {
        let fp = &p["flight_plan"];
        let dep = fp["departure"].as_str().unwrap_or("");
        let arr = fp["arrival"].as_str().unwrap_or("");
        if !airports.iter().any(|a| a.eq_ignore_ascii_case(dep) || a.eq_ignore_ascii_case(arr)) {
            continue;
        }
        if let Some(k) = p["callsign"].as_str().and_then(Known::parse) {
            list.push(k);
        }
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atc::normalize;

    fn codes(r: &Resolver, text: &str) -> Vec<String> {
        r.resolve(&normalize(text)).into_iter().map(|h| format!("{}{}{}", h.code, if h.own { "!" } else { "" }, if h.fixed { "~" } else { "" })).collect()
    }

    #[test]
    fn parses_known() {
        let k = Known::parse("AAR8951").unwrap();
        assert_eq!((k.code.as_str(), k.telephony.as_str()), ("AAR8951", "ASIANA"));
        let k = Known::parse("Air Busan 8011").unwrap();
        assert_eq!(k.code, "ABL8011");
        assert!(Known::parse("Nowhere Air 12").is_none());
    }

    #[test]
    fn table_only() {
        let r = Resolver::new(None, vec![]);
        // Lines from the Gimpo VATSIM recording.
        assert_eq!(codes(&r, "AUSHANA EIGHT NINER FIVE ONE PUSH FLYING STARTUP IS APPROVED"), ["AAR8951~"]);
        assert_eq!(codes(&r, "SINGAPORE ONE ONE NINER ZERO CLEARANCE READY"), ["SIA1190"]);
        assert_eq!(codes(&r, "Asiana 143 to Kimpo Tower, confirm ready taxi"), ["AAR143"]);
        assert_eq!(codes(&r, "Gimpo Tower, is asana 8951"), ["AAR8951~"]);
        // Filler words must not turn into an airline.
        assert!(codes(&r, "and for 119 decimal 75").is_empty());
        assert!(codes(&r, "single for 10 90").is_empty());
        // Numbers that are not callsigns.
        assert!(codes(&r, "QNH ONE ZERO ZERO THREE FACING SOUTH").is_empty());
        assert!(codes(&r, "DEPARTURE FREQUENCY ONE ONE NINER DECIMAL SEVENTY FIVE SQUAWK THREE ZERO ZERO FOUR").is_empty());
    }

    #[test]
    fn number_decides_with_a_list() {
        let r = Resolver::new(None, vec![Known::parse("AAR8951").unwrap(), Known::parse("ESR1015").unwrap()]);
        assert_eq!(codes(&r, "AUSTRIAN EIGHT NINER FIVE ONE QNH ONE ZERO ZERO THREE"), ["AAR8951~"]);
        assert_eq!(codes(&r, "GALICIAN ONE ZERO ONE FIVE EXPECT DEPARTURE RUNWAY THREE TWO RIGHT"), ["ESR1015~"]);
    }

    #[test]
    fn aliases_and_sound() {
        let r = Resolver::new(None, vec![]);
        assert_eq!(codes(&r, "arisana 1006 ready for push"), ["AAR1006~"]);
        assert_eq!(codes(&r, "AIRBRUSSAN EIGHT ZERO ONE FIVE"), ["ABL8015~"]);
        assert_eq!(codes(&r, "We are ASIAN ONE ZERO FIVE"), ["AAR105~"]);
        assert_eq!(skeleton("aushana"), skeleton("asiana"));
    }

    #[test]
    fn remembers_numbers_within_a_session() {
        let r = Resolver::new(None, vec![]);
        assert_eq!(codes(&r, "ASIANA EIGHT NINER FIVE ONE CLEARANCE READY"), ["AAR8951"]);
        // Later the name is garbled beyond recognition, but the number was learned.
        assert_eq!(codes(&r, "hi shannon 8951 push and start approved"), ["AAR8951~"]);
        assert_eq!(codes(&r, "RUZYNE EIGHT NINER FIVE ONE FACE SOUTH"), ["AAR8951~"]);
    }

    #[test]
    fn one_odd_name_does_not_take_over_a_number() {
        let r = Resolver::new(None, vec![]);
        assert_eq!(codes(&r, "lufthansa 1432 cleared to land"), ["DLH1432"]);
        assert_eq!(codes(&r, "asiana 1432 wind calm"), ["AAR1432"]);
        assert_eq!(codes(&r, "asian 1432 runway 32R"), ["AAR1432~"]);
        assert_eq!(codes(&r, "asiana 1432 roger"), ["AAR1432"]);
        // Unclear name: the number's majority airline decides.
        assert_eq!(codes(&r, "continuation 1432 vacate left"), ["AAR1432~"]);
    }

    #[test]
    fn atc_words_are_not_airlines() {
        let r = Resolver::new(None, vec![]);
        assert!(codes(&r, "contact center 127 decimal 5").is_empty());
        assert!(codes(&r, "right final 209").is_empty());
        assert_eq!(codes(&r, "tower austrian 8993"), ["AAR8993~"]);
    }

    #[test]
    fn own_number_with_one_digit_wrong() {
        let r = Resolver::new(Known::parse("KAL1277"), vec![]);
        // From a live test: the controller said 1277 both times.
        assert_eq!(codes(&r, "KOREANAIR 1227 push and start approved heading to north"), ["KAL1277!~"]);
        assert_eq!(codes(&r, "cleared for TAKEOFF KOREANAIR 127 runway 16L"), ["KAL1277!~"]);
        // Another airline with a close number is not us.
        assert_eq!(codes(&r, "ASIANA 1227 contact ground"), ["AAR1227"]);
        // A listed aircraft with that number is not us either.
        let r = Resolver::new(Known::parse("KAL1277"), vec![Known::parse("KAL1227").unwrap()]);
        assert_eq!(codes(&r, "KOREAN AIR 1227 hold position"), ["KAL1227"]);
    }

    #[test]
    fn own_callsign() {
        let r = Resolver::new(Known::parse("ABL8011"), vec![]);
        assert_eq!(codes(&r, "Air Busan 8011, contact departure 125.15"), ["ABL8011!"]);
        assert_eq!(codes(&r, "ALBUSAN EIGHT ZERO ONE ONE SQUAWK THREE ZERO ZERO FOUR"), ["ABL8011!~"]);
        assert!(codes(&r, "SQUAWK EIGHT ZERO ONE ONE").is_empty());
    }
}
