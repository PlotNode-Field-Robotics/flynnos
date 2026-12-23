//! FT-1561: one unit's private key block does not reach into another unit's
//! lines, and its own body lines stay hidden. Synthetic data only.

use kora_core::{Event, Severity, Source};
use tentacle::pipeline::{Out, Pipeline, Settings};

fn say(p: &mut Pipeline, unit: &str, at: i64, message: &str) -> String {
    let e = Event::new("DV-0", Source::Journal, at, Severity::Info, message).with_unit(unit);
    p.process(e, at)
        .into_iter()
        .find_map(|o| match o {
            Out::Event(e) if e.unit.as_deref() == Some(unit) => Some(e.message),
            _ => None,
        })
        .unwrap_or_default()
}

#[test]
fn a_key_marker_in_one_unit_leaves_another_units_lines_alone() {
    let mut p = Pipeline::new(Settings::new("DV-0"), 0).unwrap();
    let marker = ["-----BEGIN", " PRIV", "ATE KEY-----"].concat();
    let failed = "Failed with result 'exit-code'.";
    assert_eq!(say(&mut p, "a.service", 1, &marker), "<private-key>");
    assert_eq!(say(&mut p, "b.service", 2, failed), failed);
    // Its body line is hidden. It reads the same as the marker line did, so
    // it may be folded into that event rather than sent again.
    let before = p.stats.redactions;
    let body = "q".repeat(24);
    let out = say(&mut p, "a.service", 3, &body);
    assert!(out.is_empty() || out == "<private-key>", "{out}");
    assert_eq!(p.stats.redactions, before + 1);
}

#[test]
fn a_key_that_loses_its_unit_stays_hidden() {
    let mut p = Pipeline::new(Settings::new("DV-0"), 0).unwrap();
    let marker = ["-----BEGIN", " PRIV", "ATE KEY-----"].concat();
    assert_eq!(say(&mut p, "a.service", 1, &marker), "<private-key>");
    // A digit, as base64 has: a run of letters alone reads as a word.
    let body = "q7".repeat(12);
    let e = Event::new("DV-0", Source::Journal, 2, Severity::Info, body.clone())
        .with_field("identifier", "a");
    for o in p.process(e, 2) {
        if let Out::Event(e) = o {
            assert!(!e.message.contains(&body), "{}", e.message);
        }
    }
}
