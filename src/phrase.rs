//! Puts standard ATC phrases, station names and destinations back when Whisper mangles them:
//! "TOUCH BACK AND START APPROVED" -> "PUSH BACK AND START APPROVED", "Kipot Tower" -> "Gimpo Tower",
//! "CLEARED TO JETSU" -> "CLEARED TO JEJU". Only runs of plain words are touched; numbers are never
//! changed here. The raw transcript is kept in the log.

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use crate::callsign::{letters, name_similarity, skeleton};

/// Standard phraseology (ICAO / common VATSIM usage), longest first when matching.
const PHRASES: &[&str] = &[
    "push back and start up approved",
    "push back and start approved",
    "push and start approved",
    "push back approved",
    "start up approved",
    "request push and start",
    "cleared for push and start",
    "ready for push and start",
    "taxi to holding point",
    "frequency change approved",
    "readback is correct",
    "read back is correct",
    "readback correct",
    "read back correct",
    "say again callsign",
    "say again all after",
    "cleared for takeoff",
    "cleared to land",
    "line up and wait",
    "line up behind",
    "hold short of",
    "hold short",
    "holding point",
    "continue taxi",
    "give way to",
    "cross runway",
    "report ready",
    "ready for departure",
    "ready to copy",
    "ifr clearance",
    "clearance ready",
    "as filed",
    "climb via sid",
    "descend via star",
    "departure frequency",
    "initial climb",
    "climb and maintain",
    "descend and maintain",
    "when able",
    "squawk ident",
    "go around",
    "traffic in sight",
    "how do you read",
    "loud and clear",
    "radio check",
    "say again",
    "go ahead",
    "good day",
    "face south",
    "face north",
    "face east",
    "face west",
    "wind calm",
    "wilco",
    "roger",
    "affirm",
    "negative",
    "standby",
    "vacate",
    "confirm",
    "correction",
    "disregard",
    "unable",
];

/// ATC units: "<station> Tower" etc. The station name is corrected, the unit word kept.
const STATIONS: &[&str] = &["Gimpo", "Incheon", "Seoul", "Jeju", "Gimhae", "Busan", "Daegu", "Gwangju", "Cheongju", "Ulsan", "Yeosu"];
/// How Whisper wrote station names on the Gimpo VATSIM recording.
const STATION_ALIASES: &[(&str, &[&str])] = &[(
    "Gimpo",
    &["kimpo", "kipot", "kipo", "kepot", "kepo", "keput", "kenpo", "kinpo", "kimbo", "cimber", "gimbal", "kinsu", "kins", "kipput"],
)];

fn station_similarity(heard: &str, station: &str) -> f64 {
    let h = letters(heard);
    let alias_hit = STATION_ALIASES
        .iter()
        .filter(|(s, _)| *s == station)
        .flat_map(|(_, a)| a.iter())
        .any(|a| *a == h);
    if alias_hit { 1.0 } else { name_similarity(heard, station) }
}

/// Similarity for phrases: edit distance on the letters (or on the sound key when the spelling
/// is already close), which unlike Jaro-Winkler does not reward a shared start
/// ("squawk" must not become "squawk ident").
fn phrase_similarity(cand: &str, target: &str) -> f64 {
    let spelled = strsim::normalized_levenshtein(cand, target);
    let (cs, ts) = (skeleton(cand), skeleton(target));
    let sounded = if spelled >= 0.75 && cs.len() >= 3 { strsim::normalized_levenshtein(&cs, &ts) * 0.95 } else { 0.0 };
    spelled.max(sounded)
}
static UNIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b([a-z]+)\s+(tower|ground|delivery|approach|departure|apron|control|center|radar)\b").unwrap()
});

/// Destinations after "cleared to".
const DESTINATIONS: &[&str] = &[
    "Jeju", "Gimhae", "Incheon", "Gimpo", "Ulsan", "Yeosu", "Gwangju", "Cheongju", "Daegu", "Muan", "Yangyang", "Pohang",
    "Sacheon", "Wonju", "Gunsan", "Narita", "Haneda", "Kansai", "Fukuoka", "Shanghai", "Beijing", "Taipei", "Songshan",
];
static CLEARED_TO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bcleared\s+to\s+([a-z]+)(\s+[a-z]+)?").unwrap());

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Fix {
    pub from: String,
    pub to: String,
}

/// Match the case style of the original: all caps stays all caps.
fn styled(original: &str, canonical: &str) -> String {
    let caps = original.chars().filter(|c| c.is_alphabetic()).all(|c| c.is_uppercase());
    if caps { canonical.to_uppercase() } else { canonical.to_string() }
}

fn threshold(target_len: usize) -> f64 {
    match target_len {
        0..=7 => 0.88,
        8..=11 => 0.85,
        _ => 0.80,
    }
}

/// Correct a transcript. Returns the new text and what was changed.
pub fn correct(text: &str) -> (String, Vec<Fix>) {
    let mut fixes = Vec::new();
    let mut text = text.to_string();

    // 1. Station names before a unit word: "Kipot Tower" -> "Gimpo Tower".
    let mut out = String::new();
    let mut last = 0;
    for c in UNIT.captures_iter(&text) {
        let name = c.get(1).unwrap();
        if name.as_str().len() < 3 {
            continue;
        }
        let best = STATIONS
            .iter()
            .map(|s| (s, station_similarity(name.as_str(), s)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|(s, score)| *score >= 0.8 && !s.eq_ignore_ascii_case(name.as_str()));
        if let Some((s, _)) = best {
            out.push_str(&text[last..name.start()]);
            let to = styled(name.as_str(), s);
            fixes.push(Fix { from: name.as_str().to_string(), to: to.clone() });
            out.push_str(&to);
            last = name.end();
        }
    }
    out.push_str(&text[last..]);
    text = out;

    // 2. Destination after "cleared to": "CLEARED TO JET ZULU" -> "CLEARED TO JEJU".
    if let Some(c) = CLEARED_TO.captures(&text) {
        let one = c.get(1).unwrap();
        let two = c.get(2);
        let mut best: Option<(&str, f64, usize)> = None; // (destination, score, end of replaced span)
        for (cand, end) in [(one.as_str().to_string(), one.end())]
            .into_iter()
            .chain(two.map(|t| (format!("{}{}", one.as_str(), t.as_str().trim()), t.end())))
        {
            for d in DESTINATIONS {
                let s = name_similarity(&cand, d);
                if s >= 0.8 && best.is_none_or(|b| s > b.1) {
                    best = Some((d, s, end));
                }
            }
        }
        if let Some((d, _, end)) = best {
            let from = text[one.start()..end].to_string();
            if !letters(&from).eq_ignore_ascii_case(d) {
                let to = styled(&from, d);
                fixes.push(Fix { from: from.clone(), to: to.clone() });
                text = format!("{}{}{}", &text[..one.start()], to, &text[end..]);
            }
        }
    }

    // 3. Phrases over runs of plain words.
    let word = Regex::new(r"[A-Za-z']+|\S+").unwrap();
    // Spoken digits ("THREE", "NINER") are numbers, not words a phrase may absorb.
    const DIGIT_WORDS: &[&str] = &["zero", "one", "two", "three", "tree", "four", "five", "fife", "six", "seven", "eight", "nine", "niner"];
    let tokens: Vec<(usize, usize, bool)> = word
        .find_iter(&text)
        .map(|m| {
            let w = m.as_str();
            let plain = w.chars().all(|c| c.is_ascii_alphabetic() || c == '\'') && !DIGIT_WORDS.contains(&w.to_lowercase().as_str());
            (m.start(), m.end(), plain)
        })
        .collect();
    // Every (span, phrase) pair over the threshold, then the best ones that do not overlap.
    let mut cands: Vec<(f64, usize, usize, &str)> = Vec::new(); // score, first token, length, phrase
    for p in PHRASES {
        let n = p.split_whitespace().count();
        let target = letters(p);
        for i in 0..tokens.len() {
            // One word more or fewer than the phrase ("take off" for "takeoff"), never for 1-2 word phrases.
            let lens: &[usize] = if n >= 3 { &[n, n + 1, n - 1] } else { &[n, n + 1] };
            for &len in lens {
                if i + len > tokens.len() || (i..i + len).any(|j| !tokens[j].2) {
                    continue;
                }
                let cand = letters(&text[tokens[i].0..tokens[i + len - 1].1]);
                // About the same length only: a span with an extra word ("hold short of PAPA")
                // must never be replaced, or the extra word (the taxiway) is lost.
                if cand.len().abs_diff(target.len()) > 2 || (n == 1 && len != 1) {
                    continue;
                }
                // Short phrases are easy to hit by accident: the first letter must agree
                // ("for clearance" is not "IFR clearance", "ifo clearance" is).
                if n <= 2 && cand.chars().next() != target.chars().next() {
                    continue;
                }
                let score = if cand == target { 1.0 } else { phrase_similarity(&cand, &target) };
                if score < threshold(target.len()) {
                    continue;
                }
                // A wider window is only for a phrase split differently ("take off"); if the phrase
                // already fits without the extra word, keep that word ("departure frequency IS").
                if len > n {
                    let fits = |a: usize| {
                        let sub = letters(&text[tokens[a].0..tokens[a + n - 1].1]);
                        sub.len().abs_diff(target.len()) <= 2 && phrase_similarity(&sub, &target) >= threshold(target.len())
                    };
                    if fits(i) || fits(i + 1) {
                        continue;
                    }
                }
                cands.push((score, i, len, p));
            }
        }
    }
    // Longer spans first (a whole "push back and start approved" beats "start up approved"
    // inside it), then the better score.
    cands.sort_by(|a, b| b.2.cmp(&a.2).then(b.0.total_cmp(&a.0)));
    let mut used = vec![false; tokens.len()];
    let mut replacements: Vec<(usize, usize, String, String)> = Vec::new(); // byte span, from, to
    for (_, i, len, p) in cands {
        if (i..i + len).any(|j| used[j]) {
            continue;
        }
        (i..i + len).for_each(|j| used[j] = true);
        let span = &text[tokens[i].0..tokens[i + len - 1].1];
        if letters(span) != letters(p) {
            replacements.push((tokens[i].0, tokens[i + len - 1].1, span.to_string(), styled(span, p)));
        }
    }
    replacements.sort_by_key(|r| std::cmp::Reverse(r.0));
    for (start, end, from, to) in replacements {
        text.replace_range(start..end, &to);
        fixes.push(Fix { from, to });
    }
    (text, fixes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(s: &str) -> String {
        correct(s).0
    }

    #[test]
    fn phrases_from_the_gimpo_recording() {
        assert_eq!(fixed("QNH ONE ZERO ZERO THREE TOUCH BACK AND START APPROVED"), "QNH ONE ZERO ZERO THREE PUSH BACK AND START APPROVED");
        assert_eq!(fixed("Say again last cosign for PUSH BACK"), "Say again last cosign for PUSH BACK");
        assert_eq!(fixed("AUSHANA EIGHT NINER FIVE ONE PUSH FLYING STARTUP IS APPROVED"), "AUSHANA EIGHT NINER FIVE ONE PUSH FLYING START UP APPROVED");
        assert_eq!(fixed("readback is correct, contact departure"), "readback is correct, contact departure");
        assert_eq!(fixed("read back corect"), "readback correct");
        assert_eq!(fixed("line up and weight runway 32R"), "line up and wait runway 32R");
        // Same letters: nothing to fix.
        assert_eq!(fixed("cleared for take off"), "cleared for take off");
    }

    #[test]
    fn stations_and_destinations() {
        assert_eq!(fixed("Asiana 143 to Kimpo Tower, confirm ready taxi"), "Asiana 143 to Gimpo Tower, confirm ready taxi");
        assert_eq!(fixed("Kipot tower, roger"), "Gimpo tower, roger");
        assert_eq!(fixed("CLEARED TO JETSU EXPECT DEPARTURE"), "CLEARED TO JEJU EXPECT DEPARTURE");
        assert_eq!(fixed("cleared to Jeju via BULTI 1J"), "cleared to Jeju via BULTI 1J");
        assert_eq!(fixed("Kennedy Tower, line up and wait"), "Kennedy Tower, line up and wait");
    }

    #[test]
    fn never_drops_words() {
        // Mistakes seen on the Gimpo recording before the length rule.
        for s in [
            "TAXI TO HOLDING POINT RUNWAY THREE TWO RIGHT VIA PAPA",
            "HOLD SHORT OF PAPA",
            "CONTINUE TAXI PAPA",
            "standby for your clearance",
            "clearance to Jeju",
            "continue push",
            "departure frequency is 119.75",
            "taxi to holding point to",
            "say again i",
            "cleared for push and start",
            "standby for clearance",
        ] {
            assert_eq!(fixed(s), s, "{s}");
        }
    }

    #[test]
    fn leaves_numbers_and_normal_words() {
        let s = "Korean Air 1234, climb flight level 260, squawk 3022";
        assert_eq!(fixed(s), s);
        assert_eq!(fixed("we are ready"), "we are ready");
    }
}
