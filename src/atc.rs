//! Pulls the items a pilot must read back (squawk, flight level, heading, frequency, ...)
//! out of a transcript, puts them in one format, and checks that each value is possible.
//!
//! Whisper writes numbers in many ways ("3-0-0", "three zero zero", "300", "125 point 15").
//! `normalize` turns them into plain digits first; `extract` then matches ATC phrases.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde::Serialize;

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Atis,
    Squawk,
    FlightLevel,
    Altitude,
    Heading,
    Speed,
    Runway,
    Frequency,
    Qnh,
    Altimeter,
    /// Taxi clearance limit: "holding point runway 32R" or "holding point P3".
    HoldingPoint,
    /// Taxi route: "via Papa 3, Alpha" -> "P3 A".
    Via,
    HoldShort,
    Cross,
    /// Pushback direction: "face north", "heading to north", "tail east".
    Face,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Slot {
    pub kind: Kind,
    pub value: String,
    /// False when the value is impossible or unusual (e.g. a squawk with an 8 in it).
    pub ok: bool,
    /// Byte range of the phrase in the normalized text, for highlighting.
    #[serde(skip)]
    pub span: (usize, usize),
    /// Changed to match airport data (e.g. runway 33 -> 32R at Gimpo).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fixed: bool,
}

impl Slot {
    pub fn label(&self) -> String {
        let v = &self.value;
        let s = match self.kind {
            Kind::Atis => format!("ATIS {v}"),
            Kind::Squawk => format!("SQK {v}"),
            Kind::FlightLevel => format!("FL{v}"),
            Kind::Altitude => format!("ALT {v}"),
            Kind::Heading => match v.split_once(' ') {
                Some((dir, hdg)) => format!("{dir} HDG {hdg}"),
                None => format!("HDG {v}"),
            },
            Kind::Speed => format!("SPD {v}"),
            Kind::Runway => format!("RWY {v}"),
            Kind::Frequency => format!("FREQ {v}"),
            Kind::Qnh => format!("QNH {v}"),
            Kind::Altimeter => format!("ALTM {v}"),
            Kind::HoldingPoint => format!("HP {v}"),
            Kind::Via => format!("VIA {v}"),
            Kind::HoldShort => format!("HOLD SHORT {v}"),
            Kind::Cross => format!("CROSS {v}"),
            Kind::Face => v.clone(),
        };
        if self.ok { s } else { format!("{s} (check)") }
    }
}

/// One line for the console, e.g. "SQK 2341 | FL300 | RWY 32L". Empty when nothing was found.
#[cfg_attr(not(test), allow(dead_code))]
pub fn summary(slots: &[Slot]) -> String {
    slots.iter().map(Slot::label).collect::<Vec<_>>().join(" | ")
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid regex")
}

static WORD_DIGIT: LazyLock<Regex> =
    LazyLock::new(|| re(r"\b(zero|one|two|three|tree|four|fower|five|fife|six|seven|eight|nine|niner)\b"));
/// "seventy five" -> 75, "twenty" -> 20 (used in frequencies like "119 decimal seventy five").
static TENS: LazyLock<Regex> = LazyLock::new(|| {
    re(r"\b(twenty|thirty|forty|fifty|sixty|seventy|eighty|ninety)(?:[\s-]+(\d)\b)?")
});
static THOUSANDS_COMMA: LazyLock<Regex> = LazyLock::new(|| re(r"\b(\d{1,2}),(\d{3})\b"));
/// Single digits separated by spaces, commas or hyphens: "3-0-0", "2 3 4 1", "1, 2, 5".
static DIGIT_RUN: LazyLock<Regex> = LazyLock::new(|| re(r"\b\d\b(?:(?:\s*[-,]\s*|\s+)\d\b)+"));
static THOUSAND: LazyLock<Regex> = LazyLock::new(|| re(r"\b(\d{1,2})\s+thousand(?:\s+(\d)\s+hundred)?\b"));
static HUNDRED: LazyLock<Regex> = LazyLock::new(|| re(r"\b(\d{1,2})\s+hundred\b"));
static DECIMAL: LazyLock<Regex> = LazyLock::new(|| re(r"\b(\d{2,3})\s*(?:decimal|point|dot)\s*(\d{1,3})\b"));
/// Whisper often hears "runway two two" as "running 2-2".
static RUNNING: LazyLock<Regex> = LazyLock::new(|| re(r"\brunning\s+(\d)"));
/// Runway side after "runway N", including how Whisper mishears it ("light", "ride", "lift").
static RUNWAY_SIDE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"\brunway\s*(\d{1,2})\s*,?\s*(left|lift|laughed|right|rite|ride|light|write|rights|center|centre|central)\b")
});
/// "three two right" without "runway" before it: a runway number (01-36) plus a side word.
static BARE_SIDE: LazyLock<Regex> =
    LazyLock::new(|| re(r"\b(0[1-9]|[12]\d|3[0-6])\s*,?\s*(left|right|center|centre)\b"));

fn side_letter(word: &str) -> &'static str {
    match word {
        "left" | "lift" | "laughed" => "l",
        "center" | "centre" | "central" => "c",
        _ => "r", // right, rite, ride, light, write, rights
    }
}

/// Lowercase text with spoken numbers turned into digits.
pub fn normalize(text: &str) -> String {
    let s = text.to_lowercase();
    let s = WORD_DIGIT.replace_all(&s, |c: &Captures| {
        match &c[1] {
            "zero" => "0",
            "one" => "1",
            "two" => "2",
            "three" | "tree" => "3",
            "four" | "fower" => "4",
            "five" | "fife" => "5",
            "six" => "6",
            "seven" => "7",
            "eight" => "8",
            _ => "9",
        }
        .to_string()
    });
    let s = TENS.replace_all(&s, |c: &Captures| {
        let tens = match &c[1] {
            "twenty" => 2,
            "thirty" => 3,
            "forty" => 4,
            "fifty" => 5,
            "sixty" => 6,
            "seventy" => 7,
            "eighty" => 8,
            _ => 9,
        };
        let unit: u32 = c.get(2).map_or(0, |m| m.as_str().parse().unwrap_or(0));
        format!("{}", tens * 10 + unit)
    });
    let s = THOUSANDS_COMMA.replace_all(&s, "$1$2");
    let s = DIGIT_RUN.replace_all(&s, |c: &Captures| c[0].chars().filter(char::is_ascii_digit).collect::<String>());
    let s = THOUSAND.replace_all(&s, |c: &Captures| {
        let n: u32 = c[1].parse().unwrap_or(0);
        let h: u32 = c.get(2).map_or(0, |m| m.as_str().parse().unwrap_or(0));
        (n * 1000 + h * 100).to_string()
    });
    let s = HUNDRED.replace_all(&s, |c: &Captures| (c[1].parse::<u32>().unwrap_or(0) * 100).to_string());
    let s = DECIMAL.replace_all(&s, "$1.$2");
    let s = RUNNING.replace_all(&s, "runway $1");
    let s = RUNWAY_SIDE.replace_all(&s, |c: &Captures| format!("runway {}{}", &c[1], side_letter(&c[2])));
    let s = BARE_SIDE.replace_all(&s, |c: &Captures| format!("{}{}", &c[1], side_letter(&c[2])));
    s.into_owned()
}

static SQUAWK: LazyLock<Regex> = LazyLock::new(|| re(r"\bsquawk(?:ing)?\s*(?:code\s*)?(\d[\d.]*)"));
/// "flight level 260", "FL260", and "maintain level 260" (controllers often drop "flight").
static FLIGHT_LEVEL: LazyLock<Regex> = LazyLock::new(|| re(r"\b(?:flight\s*level|fl|level)\s*(\d{2,3})\b"));
/// climb / descend / maintain (also -ing, -s), any of a few joining words, then a number, and
/// what follows it: "descend to reach 180", "descending 12000", "maintain 250 knots".
static ALT_VERB: LazyLock<Regex> = LazyLock::new(|| {
    re(r"\b(?:climb|descend|maintain)(?:ing|s)?(?:\s+(?:and|to|for|at|reach|reaching|altitude|climb|descend|maintain|maintaining|now))*\s*,?\s*(\d{2,5})\b(?:\s*(knots|kts|feet|ft)\b)?")
});
static ALT_FEET: LazyLock<Regex> = LazyLock::new(|| re(r"\b(\d{3,5})\s*(?:feet|ft)\b"));
/// "turn left heading 230", "right heading 250", "time left heading 230" (turn misheard).
static HEADING: LazyLock<Regex> =
    LazyLock::new(|| re(r"\b(?:(?:turn|time|term|tune)\s+)?(?:(left|right)\s+)?heading\s*(\d{1,3})\b"));
static SPEED_VERB: LazyLock<Regex> =
    LazyLock::new(|| re(r"\b(?:speed|reduce|increase)(?:\s+speed)?(?:\s+to)?\s*(\d{3})\b"));
static SPEED_KNOTS: LazyLock<Regex> = LazyLock::new(|| re(r"\b(\d{3})\s*(?:knots|kts)\b"));
static RUNWAY: LazyLock<Regex> = LazyLock::new(|| re(r"\brunway\s*(\d{1,2})\s*([lrc])?\b"));
/// "22R" on its own (no "runway" before it): two digits plus a side letter is distinctive enough.
static RUNWAY_BARE: LazyLock<Regex> = LazyLock::new(|| re(r"\b(\d{2})([lrc])\b"));
static FREQUENCY: LazyLock<Regex> = LazyLock::new(|| re(r"\b(1[1-3]\d)\.(\d{1,3})\b"));
static QNH: LazyLock<Regex> = LazyLock::new(|| re(r"\bqnh\s*(\d{3,4})\b"));
static ALTIMETER: LazyLock<Regex> = LazyLock::new(|| re(r"\baltimeter\s*(\d{2})\.?(\d{2})\b"));
static ATIS: LazyLock<Regex> = LazyLock::new(|| {
    re(r"\binformation\s+(alpha|bravo|charlie|delta|echo|foxtrot|golf|hotel|india|juliett?|kilo|lima|mike|november|oscar|papa|quebec|romeo|sierra|tango|uniform|victor|whiskey|x-?ray|yankee|zulu)\b")
});

const PHONETIC: &str = "alpha|alfa|bravo|charlie|delta|echo|foxtrot|golf|hotel|india|juliett?|kilo|lima|mike|november|oscar|papa|pappa|quebec|romeo|sierra|tango|uniform|victor|whiskey|whisky|x-?ray|yankee|zulu";

/// One taxiway: "papa 3", "alpha", or "p3".
fn twy() -> String {
    format!(r"(?:(?:{PHONETIC})(?:\s*\d{{1,2}})?|[a-z]\d{{1,2}})")
}
static ROUTE_ITEM: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"\b(?:{}|[a-z])\b", twy())));
static VIA: LazyLock<Regex> = LazyLock::new(|| {
    // Inside a route, a single letter is a taxiway too ("via P3 P then A").
    let t = format!(r"(?:{}|[a-z]\b)", twy());
    // "be"/"vie": how Whisper writes a quick "via" before a taxiway.
    re(&format!(r"\b(?:via|vie|be)\s+({t}(?:\s*,?\s*(?:and\s+|then\s+)?{t})*)\b"))
});
static HOLDING_POINT: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"\bholding\s+point\s+(?:(?:to|or|of|at)\s+)?(?:runway\s*(\d{{1,2}}[lrc]?)\b|({})\b)", twy())));
static HOLD_SHORT: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(r"\bhold(?:ing)?\s+short\s+(?:of\s+)?(?:runway\s*(\d{{1,2}}[lrc]?)\b|({})\b)", twy()))
});
/// Pushback direction. "heading" only counts with a compass word, so "heading 270" stays a heading.
static FACE: LazyLock<Regex> = LazyLock::new(|| {
    // "out" after face/facing: how Whisper hears "south" ("FACE OUT QNH 1005").
    re(r"\b(face|facing|heading|nose|tail)(?:\s+(?:to|towards|toward|the))*\s+(north|south|east|west|out)\b")
});
static CROSS: LazyLock<Regex> = LazyLock::new(|| re(r"\bcross(?:ing)?\s+runway\s*(\d{1,2}[lrc]?)\b"));

/// "papa 3" -> "P3", "p3" -> "P3", "alpha" -> "A".
fn taxiway_code(t: &str) -> String {
    let mut words = t.split_whitespace();
    let first = words.next().unwrap_or("");
    let letter = first.chars().next().map(|c| c.to_ascii_uppercase()).unwrap_or('?');
    let digits: String = t.chars().filter(char::is_ascii_digit).collect();
    format!("{letter}{digits}")
}

/// "32r" -> "32R", "2" -> "02".
fn runway_code(t: &str) -> String {
    let n: u32 = t.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0);
    let side: String = t.chars().filter(char::is_ascii_alphabetic).collect::<String>().to_uppercase();
    format!("{n:02}{side}")
}

/// Find read-back items in a transcript, in the order they were spoken.
pub fn extract(text: &str) -> Vec<Slot> {
    extract_normalized(&normalize(text))
}

/// Same as `extract`, on text already passed through `normalize`; spans point into `s`.
pub fn extract_normalized(s: &str) -> Vec<Slot> {
    let s = s.to_string();
    let mut found: Vec<Slot> = Vec::new();
    let mut add = |m: regex::Match, kind: Kind, value: String, ok: bool| {
        if !found.iter().any(|f| f.kind == kind && f.value == value) {
            found.push(Slot { kind, value, ok, span: (m.start(), m.end()), fixed: false });
        }
    };

    for c in ATIS.captures_iter(&s) {
        let w = &c[1];
        let mut name = w.replace('-', "");
        name[..1].make_ascii_uppercase();
        add(c.get(0).unwrap(), Kind::Atis, name, true);
    }
    for c in SQUAWK.captures_iter(&s) {
        let digits: String = c[1].chars().filter(char::is_ascii_digit).collect();
        // Transponder codes are octal: four digits, each 0-7.
        let ok = digits.len() == 4 && digits.chars().all(|d| d <= '7');
        add(c.get(0).unwrap(), Kind::Squawk, digits, ok);
    }
    for c in FLIGHT_LEVEL.captures_iter(&s) {
        let n: u32 = c[1].parse().unwrap_or(0);
        add(c.get(0).unwrap(), Kind::FlightLevel, format!("{n:03}"), (10..=600).contains(&n) && n % 10 == 0);
    }
    for c in ALT_VERB.captures_iter(&s) {
        let n: u32 = c[1].parse().unwrap_or(0);
        match c.get(2).map(|m| m.as_str()) {
            Some("knots" | "kts") => continue, // "maintain 250 knots" is a speed
            Some(_) => add(c.get(0).unwrap(), Kind::Altitude, n.to_string(), (100..=19_000).contains(&n) && n % 100 == 0),
            // Two or three digits after climb/descend is a flight level: "descend to reach 180".
            None if n < 1000 => add(c.get(0).unwrap(), Kind::FlightLevel, format!("{n:03}"), (10..=600).contains(&n) && n % 10 == 0),
            None => add(c.get(0).unwrap(), Kind::Altitude, n.to_string(), (1000..=19_000).contains(&n) && n % 100 == 0),
        }
    }
    for c in ALT_FEET.captures_iter(&s) {
        let n: u32 = c[1].parse().unwrap_or(0);
        add(c.get(0).unwrap(), Kind::Altitude, n.to_string(), (100..=19_000).contains(&n) && n % 100 == 0);
    }
    for c in HEADING.captures_iter(&s) {
        let n: u32 = c[2].parse().unwrap_or(0);
        let value = match c.get(1) {
            Some(dir) => format!("{} {n:03}", dir.as_str().to_uppercase()),
            None => format!("{n:03}"),
        };
        add(c.get(0).unwrap(), Kind::Heading, value, (1..=360).contains(&n) && n % 5 == 0);
    }
    for c in SPEED_VERB.captures_iter(&s).chain(SPEED_KNOTS.captures_iter(&s)) {
        let n: u32 = c[1].parse().unwrap_or(0);
        add(c.get(0).unwrap(), Kind::Speed, n.to_string(), (100..=350).contains(&n));
    }
    for c in RUNWAY.captures_iter(&s).chain(RUNWAY_BARE.captures_iter(&s)) {
        let n: u32 = c[1].parse().unwrap_or(0);
        let side = c.get(2).map_or(String::new(), |m| m.as_str().to_uppercase());
        add(c.get(0).unwrap(), Kind::Runway, format!("{n:02}{side}"), (1..=36).contains(&n));
    }
    for c in FREQUENCY.captures_iter(&s) {
        let mhz: f32 = format!("{}.{}", &c[1], &c[2]).parse().unwrap_or(0.0);
        add(c.get(0).unwrap(), Kind::Frequency, format!("{}.{}", &c[1], &c[2]), (118.0..=136.975).contains(&mhz));
    }
    for c in QNH.captures_iter(&s) {
        let n: u32 = c[1].parse().unwrap_or(0);
        add(c.get(0).unwrap(), Kind::Qnh, n.to_string(), (900..=1100).contains(&n));
    }
    for c in ALTIMETER.captures_iter(&s) {
        let v: f32 = format!("{}.{}", &c[1], &c[2]).parse().unwrap_or(0.0);
        add(c.get(0).unwrap(), Kind::Altimeter, format!("{}.{}", &c[1], &c[2]), (28.0..=31.0).contains(&v));
    }

    for c in HOLDING_POINT.captures_iter(&s) {
        let (v, ok) = match (c.get(1), c.get(2)) {
            (Some(r), _) => {
                let code = runway_code(r.as_str());
                let n: u32 = code[..2].parse().unwrap_or(0);
                (format!("RWY {code}"), (1..=36).contains(&n))
            }
            (_, Some(t)) => (taxiway_code(t.as_str()), true),
            _ => continue,
        };
        add(c.get(0).unwrap(), Kind::HoldingPoint, v, ok);
    }
    for c in VIA.captures_iter(&s) {
        let route: Vec<String> = ROUTE_ITEM.find_iter(&c[1]).filter(|t| !matches!(t.as_str(), "and" | "then")).map(|t| taxiway_code(t.as_str())).collect();
        add(c.get(0).unwrap(), Kind::Via, route.join(" "), true);
    }
    for c in HOLD_SHORT.captures_iter(&s) {
        let v = match (c.get(1), c.get(2)) {
            (Some(r), _) => format!("RWY {}", runway_code(r.as_str())),
            (_, Some(t)) => taxiway_code(t.as_str()),
            _ => continue,
        };
        add(c.get(0).unwrap(), Kind::HoldShort, v, true);
    }
    for c in FACE.captures_iter(&s) {
        let which = if &c[1] == "tail" { "TAIL" } else { "FACE" };
        if &c[2] == "out" && &c[1] == "heading" {
            continue; // "heading out" is not a direction
        }
        let dir = if &c[2] == "out" { "SOUTH".to_string() } else { c[2].to_uppercase() };
        add(c.get(0).unwrap(), Kind::Face, format!("{which} {dir}"), true);
    }
    for c in CROSS.captures_iter(&s) {
        add(c.get(0).unwrap(), Kind::Cross, format!("RWY {}", runway_code(&c[1])), true);
    }

    // A runway inside "holding point runway 32R" or "hold short of runway 14L" is already said there.
    let spans: Vec<(usize, usize)> = found.iter().map(|f| f.span).collect();
    found.retain(|f| !spans.iter().any(|&(a, b)| (a, b) != f.span && a <= f.span.0 && f.span.1 <= b));
    found.sort_by_key(|f| f.span.0);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(text: &str) -> String {
        summary(&extract(text))
    }

    #[test]
    fn normalizes_spoken_numbers() {
        assert_eq!(normalize("Climb flight level three zero zero"), "climb flight level 300");
        assert_eq!(normalize("squawk 2-3-4-1"), "squawk 2341");
        assert_eq!(normalize("contact one two five decimal one five"), "contact 125.15");
        assert_eq!(normalize("descend five thousand"), "descend 5000");
        assert_eq!(normalize("climb one one thousand"), "climb 11000");
        assert_eq!(normalize("RVR more than 6,000"), "rvr more than 6000");
        assert_eq!(normalize("runway three two left"), "runway 32l");
        assert_eq!(normalize("heading two seven zero"), "heading 270");
        assert_eq!(normalize("running 2-2 right, cleared for takeoff"), "runway 22r, cleared for takeoff");
        assert_eq!(normalize("ONE ONE NINER DECIMAL SEVENTY FIVE"), "119.75");
    }

    #[test]
    fn clearance() {
        assert_eq!(
            labels("Air Busan 8011, cleared to Jeju via BOPTA 1W departure, runway 32L, climb via SID, squawk 2341, information Alpha"),
            "RWY 32L | SQK 2341 | ATIS Alpha"
        );
        assert_eq!(
            labels("cleared to Jeju, runway three two left, initial climb five thousand feet, squawk two three four one"),
            "RWY 32L | ALT 5000 | SQK 2341"
        );
    }

    #[test]
    fn real_transcripts() {
        // Lines the prototype produced from LiveATC (JFK) and synthetic speech.
        assert_eq!(labels("Air Busan 8011, Climb and maintain flight level 3-0-0"), "FL300");
        assert_eq!(labels("Korean Air 123, descend to flight level 150, QNH 1013"), "FL150 | QNH 1013");
        assert_eq!(
            labels("American 167 heavy, windcom, RBR more than 6,000, runway 2, right, cleared for takeoff."),
            // Really "22 right": a mishearing only the airport's runway list (step 3) can catch.
            "RWY 02R"
        );
        assert_eq!(labels("Japan 6 heavy taxi Juliet, hold short, runway 22 right, remain this frequency."), "RWY 22R");
        assert_eq!(labels("Air Busan 8011, contact Seoul Departure 125.15"), "FREQ 125.15");
        assert_eq!(labels("Delta 625, fly runway heading, contact departure, good day"), "");
        assert_eq!(labels("cleared for takeoff, 22R, Delta, 625"), "RWY 22R");
        assert_eq!(labels("And cover 5436, wind calm, running 2-2 right, cleared for takeoff, 22R"), "RWY 22R");
        assert_eq!(labels("departure Delta, 625L"), "");
        assert_eq!(labels("AS FILE CLIMB MAINTAIN LEVEL TWO SIX ZERO"), "FL260");
        // Gimpo VATSIM, jacktol large-v3 output style
        assert_eq!(
            labels("DEPARTURE RUNWAY THREE TWO RIGHT FLIGHT LEVEL TWO SIX ZERO DEPARTURE FREQUENCY ONE ONE NINER DECIMAL SEVENTY FIVE SQUAWK THREE ZERO TWO TWO"),
            "RWY 32R | FL260 | FREQ 119.75 | SQK 3022"
        );
    }

    #[test]
    fn flags_impossible_values() {
        // The synthetic test once came out as "squawk 23.1".
        assert_eq!(labels("runway 32L, climb payo, squawk 23.1"), "RWY 32L | SQK 231 (check)");
        assert_eq!(labels("squawk 2389"), "SQK 2389 (check)");
        assert_eq!(labels("climb flight level 305"), "FL305 (check)");
        assert_eq!(labels("turn left heading 400"), "LEFT HDG 400 (check)");
        assert_eq!(labels("contact tower 140.5"), "");
        assert_eq!(labels("contact tower 138.5"), "FREQ 138.5 (check)");
    }

    #[test]
    fn runway_sides() {
        assert_eq!(labels("RUNWAY THREE FOUR LIGHT"), "RWY 34R");
        assert_eq!(labels("runway 34 ride, cleared for takeoff"), "RWY 34R");
        assert_eq!(labels("runway 16 lift line up and wait"), "RWY 16L");
        assert_eq!(labels("CLEARED FOR TAKEOFF THREE FOUR RIGHT"), "RWY 34R");
        assert_eq!(labels("expect departure three two left"), "RWY 32L");
    }

    #[test]
    fn taxi_items() {
        assert_eq!(
            labels("TAXI TO HOLDING POINT RUNWAY THREE TWO RIGHT VIA PAPA THREE PAPA ALPHA"),
            "HP RWY 32R | VIA P3 P A"
        );
        assert_eq!(labels("taxi to holding point P3 via Bravo, Charlie, hold short of runway 14L"), "HP P3 | VIA B C | HOLD SHORT RWY 14L");
        assert_eq!(labels("cross runway 14R, continue via alpha"), "CROSS RWY 14R | VIA A");
        assert_eq!(
            labels("ASIAN NINER FIVE ONE TAXI TO HOLDING POINT RUNWAY THREE TWO RIGHT BE PAPA THREE PAPA ALPHA"),
            "HP RWY 32R | VIA P3 P A"
        );
        assert_eq!(labels("TAXI TO HOLDING POINT TO RUNWAY THREE TWO RIGHT TAXI VIA ROMEO"), "HP RWY 32R | VIA R");
        // A SID after "via" is not a taxi route.
        assert_eq!(labels("cleared to Jeju via BULTI 1J departure"), "");
    }

    #[test]
    fn turns_and_levels_from_a_live_session() {
        // Lines from a Narita -> Fukuoka test (jacktol large-v3, after normalization).
        assert_eq!(labels("turn left HEADING 230 DESCEND MAINTAIN 4000 kilo ryanair 1"), "LEFT HDG 230 | ALT 4000");
        assert_eq!(labels("DESCEND MAINTAIN 6000 CALL RYANAIR 1277 time left HEADING 230 descend maintain"), "ALT 6000 | LEFT HDG 230");
        assert_eq!(labels("call ils 1277 right HEADING 250 victor to ils RUNWAY 16 final approach course descending 12000"), "RIGHT HDG 250 | RWY 16 | ALT 12000");
        assert_eq!(labels("descend to reach 180 by start to KOREANAIR 1277"), "FL180");
        assert_eq!(labels("they said maintain for 8000 KOREANIA 1277"), "ALT 8000");
        assert_eq!(labels("climb and maintain 5000 feet"), "ALT 5000");
        assert_eq!(labels("maintain 250 knots until 10 miles"), "SPD 250");
        assert_eq!(labels("KOLADIA 1277 descend and maintain FLIGHT LEVEL 240"), "FL240");
    }

    #[test]
    fn reference_style_items() {
        // How the hand-checked Gimpo references were written.
        assert_eq!(labels("face out QNH 1005"), "FACE SOUTH | QNH 1005");
        assert_eq!(labels("taxi to holding point runway 32R via P3 P A"), "HP RWY 32R | VIA P3 P A");
        assert_eq!(labels("taxi runway 32R via P then A"), "RWY 32R | VIA P A");
    }

    #[test]
    fn pushback_direction() {
        assert_eq!(labels("KOREANAIR 1227 push and start approved heading to north"), "FACE NORTH");
        assert_eq!(labels("PUSH BACK AND START UP APPROVED FACING SOUTH QNH ONE ZERO ZERO THREE"), "FACE SOUTH | QNH 1003");
        assert_eq!(labels("pushback approved, tail to the east"), "TAIL EAST");
        assert_eq!(labels("turn right heading two seven zero"), "RIGHT HDG 270");
    }

    #[test]
    fn approach_items() {
        assert_eq!(
            labels("turn right heading one eight zero, descend and maintain three thousand, reduce speed two one zero, altimeter two niner niner two"),
            "RIGHT HDG 180 | ALT 3000 | SPD 210 | ALTM 29.92"
        );
    }
}
