//! Console output: the transcript in plain lowercase with every read-back item and callsign
//! in CAPITALS and colour, so the parts to check stand out from all-caps model output.

use std::io::IsTerminal;

use crate::atc::{Kind, Slot};
use crate::callsign::Hit;

const RESET: &str = "\x1b[0m";
const OWN: &str = "\x1b[1;97;41m"; // bold white on red: a call for us
const CALLSIGN: &str = "\x1b[1;93m"; // yellow
const GROUND: &str = "\x1b[1;92m"; // green: runway, holding point, taxi route
const SQUAWK: &str = "\x1b[1;95m"; // magenta
const RADIO: &str = "\x1b[1;96m"; // cyan: frequency, QNH, ATIS
const LEVEL: &str = "\x1b[1;94m"; // blue: FL, altitude, heading, speed
const CHECK: &str = "\x1b[4m"; // underline on impossible values

/// Colours on when the console supports them and they were not turned off.
pub fn color_enabled(no_color: bool) -> bool {
    !no_color && std::io::stdout().is_terminal() && enable_ansi_support::enable_ansi_support().is_ok()
}

fn slot_color(kind: Kind) -> &'static str {
    match kind {
        Kind::Runway | Kind::HoldingPoint | Kind::Via | Kind::HoldShort | Kind::Cross | Kind::Face => GROUND,
        Kind::Squawk => SQUAWK,
        Kind::Frequency | Kind::Qnh | Kind::Altimeter | Kind::Atis => RADIO,
        Kind::FlightLevel | Kind::Altitude | Kind::Heading | Kind::Speed => LEVEL,
    }
}

fn hit_color(h: &Hit) -> &'static str {
    if h.own { OWN } else { CALLSIGN }
}

fn paint(s: &str, style: &str, color: bool) -> String {
    if color { format!("{style}{s}{RESET}") } else { s.to_string() }
}

/// The normalized transcript with each item's words in capitals (and colour).
pub fn text(normalized: &str, slots: &[Slot], hits: &[Hit], color: bool) -> String {
    let mut marks: Vec<(usize, usize, String)> = hits
        .iter()
        .map(|h| (h.span.0, h.span.1, hit_color(h).to_string()))
        .chain(slots.iter().map(|s| {
            let style = if s.ok { slot_color(s.kind).to_string() } else { format!("{}{CHECK}", slot_color(s.kind)) };
            (s.span.0, s.span.1, style)
        }))
        .filter(|(a, b, _)| a < b && *b <= normalized.len())
        .collect();
    marks.sort_by_key(|m| (m.0, std::cmp::Reverse(m.1)));

    let mut out = String::new();
    let mut pos = 0;
    for (a, b, style) in marks {
        if a < pos {
            continue; // overlaps an earlier mark
        }
        out.push_str(&normalized[pos..a]);
        out.push_str(&paint(&normalized[a..b].to_uppercase(), &style, color));
        pos = b;
    }
    out.push_str(&normalized[pos..]);
    out
}

/// The `>>` line: callsigns first, then the items, each in its colour.
pub fn line(hits: &[Hit], slots: &[Slot], color: bool) -> String {
    hits.iter()
        .map(|h| paint(&h.label(), hit_color(h), color))
        .chain(slots.iter().map(|s| {
            let label = if s.fixed { format!("{} [fixed]", s.label()) } else { s.label() };
            paint(&label, slot_color(s.kind), color)
        }))
        .collect::<Vec<_>>()
        .join(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atc::{extract_normalized, normalize};
    use crate::callsign::{Known, Resolver};

    #[test]
    fn capitals_mark_the_items() {
        let n = normalize("KOREAN AIR ONE TWO SEVEN SEVEN TAXI TO HOLDING POINT RUNWAY THREE FOUR RIGHT VIA CHARLIE, SQUAWK TWO THREE FOUR ONE");
        let slots = extract_normalized(&n);
        let hits = Resolver::new(Known::parse("KAL1277"), vec![]).resolve(&n);
        assert_eq!(
            text(&n, &slots, &hits, false),
            "KOREAN AIR 1277 taxi to HOLDING POINT RUNWAY 34R VIA CHARLIE, SQUAWK 2341"
        );
        assert_eq!(line(&hits, &slots, false), "*** YOU KAL1277 (Korean Air 1277) *** | HP RWY 34R | VIA C | SQK 2341");
        let colored = text(&n, &slots, &hits, true);
        assert!(colored.contains("\x1b[1;97;41mKOREAN AIR 1277\x1b[0m"));
    }
}
