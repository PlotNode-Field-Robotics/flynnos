//! FT-1125: promises become loops. A status update line that says "later",
//! "tomorrow", "next session", "will do" or "TODO" without an FT-/OL- id on
//! that line gets a plan warning (never a refusal), and open loops past their
//! due date are listed in the brief.

use crate::kinds::OPEN_LOOP;
use flynnos_items::model::{ItemState, View};
use flynnos_items::schema::HomeZone;
use serde_json::{Value, json};

/// Words and phrases that put work off.
const LATER_WORDS: &[&str] = &["later", "tomorrow", "todo"];
const LATER_PHRASES: &[&[&str]] = &[&["next", "session"], &["next", "time"], &["will", "do"]];

/// Words that say the line asks for nothing, so it puts nothing off (FT-336).
const NOTHING_PHRASES: &[&[&str]] = &[
    &["nothing", "needed"],
    &["nothing", "is", "needed"],
    &["no", "action", "needed"],
    &["no", "action", "is", "needed"],
];

/// A clause that is only this says nothing is waiting, so a "Later:" after
/// it is a label on a list, not a promise.
const NOTHING_CLAUSES: &[&[&str]] = &[
    &["nothing"],
    &["nothing", "now"],
    &["nothing", "right", "now"],
    &["nothing", "for", "now"],
];

/// The writer's own future: a clause with one is a promise whatever else it
/// says.
const OWN_FUTURE: &[&[&str]] = &[
    &["i", "ll"],
    &["i", "will"],
    &["we", "ll"],
    &["we", "will"],
    &["will", "do"],
    &["going", "to"],
];

/// The lines of `body` that put work off with no FT-/OL- id on the line,
/// trimmed, in order.
pub fn later_lines(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in body.lines() {
        // an id anywhere on the line covers it
        let has_id = words_of(line).windows(2).any(|p| {
            // `FT` or `OL` then a number (FT-12, ol 3)
            (p[0] == "ft" || p[0] == "ol")
                && !p[1].is_empty()
                && p[1].bytes().all(|b| b.is_ascii_digit())
        });
        // each clause is judged alone, so "nothing is needed" in one never
        // hides a promise in the next (FT-336)
        let mut said_nothing = false;
        let mut puts_off = false;
        for words in clauses(line) {
            let nothing = says(&words, NOTHING_PHRASES)
                || NOTHING_CLAUSES
                    .iter()
                    .any(|c| words.iter().map(String::as_str).eq(c.iter().copied()));
            said_nothing |= nothing;
            let label = said_nothing && words.first().is_some_and(|w| w == "later");
            puts_off |= says_later(&words) && (says(&words, OWN_FUTURE) || !(nothing || label));
        }
        if puts_off && !has_id {
            out.push(line.trim().to_owned());
        }
    }
    out
}

fn words_of(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

/// The words of each clause of a line: split at `. ; : ! ? , ( )`, long
/// dashes, a hyphen standing between spaces, "and" and "but". The colon of a
/// "Later:" label does not split it from what it labels.
fn clauses(line: &str) -> Vec<Vec<String>> {
    line.to_ascii_lowercase()
        .replace("later:", "later ")
        .replace(" - ", ";")
        .replace(" -- ", ";")
        .split([
            '.', ';', ':', '!', '?', ',', '(', ')', '\u{2013}', '\u{2014}',
        ])
        .flat_map(|c| {
            words_of(c)
                .split(|w| w == "and" || w == "but")
                .map(<[String]>::to_vec)
                .collect::<Vec<_>>()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

fn says_later(words: &[String]) -> bool {
    words.iter().any(|w| LATER_WORDS.contains(&w.as_str())) || says(words, LATER_PHRASES)
}

/// Do the words hold one of the phrases, in order and side by side?
fn says(words: &[String], phrases: &[&[&str]]) -> bool {
    phrases.iter().any(|ph| {
        words
            .windows(ph.len())
            .any(|w| w.iter().map(String::as_str).eq(ph.iter().copied()))
    })
}

/// The plan warning text for `lines`, at most five quoted.
pub fn later_message(lines: &[String]) -> String {
    let shown: Vec<String> = lines
        .iter()
        .take(5)
        .map(|l| {
            let l: String = l.chars().take(100).collect();
            format!("\"{l}\"")
        })
        .collect();
    let more = lines.len().saturating_sub(5);
    let tail = if more > 0 {
        format!(" (and {more} more)")
    } else {
        String::new()
    };
    format!(
        "Bosun: {} line(s) put work off with no FT- or OL- id: {}{tail}. Link a ticket, or an open_loop with a due date, so it does not get dropped",
        lines.len(),
        shown.join("; ")
    )
}

/// The `YYYY-MM-DD` of `ms` since 1970 UTC.
fn date_of(ms: i64) -> String {
    let z = ms.div_euclid(86_400_000) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn text(it: &ItemState, f: &str) -> Option<String> {
    it.fields.get(f).and_then(Value::as_str).map(str::to_owned)
}

/// Open loops whose due date is before today in the home zone `zone` (UTC
/// without one), oldest due first.
pub fn overdue_loops(view: &View, now: i64, zone: Option<&HomeZone>) -> Vec<Value> {
    let offset_s = zone.map_or(0, |z| z(now));
    let today = date_of(now.saturating_add(i64::from(offset_s) * 1000));
    let mut rows: Vec<(String, Value)> = view
        .items
        .values()
        .filter(|i| i.kind == OPEN_LOOP && !i.voided && i.closed.is_none())
        .filter(|i| text(i, "state").is_none_or(|s| s == "open"))
        .filter_map(|i| {
            let due = text(i, "due")?;
            let day = due.get(0..10)?.to_owned();
            (day < today).then(|| {
                let mut r = json!({"id": flynnos_items::ids::display(i.id),
                    "text": text(i, "text"), "due": due});
                if let Some(o) = text(i, "owes") {
                    r["owes"] = json!(o);
                }
                (day, r)
            })
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows.into_iter().map(|(_, r)| r).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_putting_off_line_with_no_id_is_found() {
        let body = "Done: the thing.\nWill do the rest tomorrow.\nTODO: check the logs\nNext session we look at it\nfine, next time FT-12 covers it\nlater, see OL-4";
        let got = later_lines(body);
        assert_eq!(
            got,
            vec![
                "Will do the rest tomorrow.",
                "TODO: check the logs",
                "Next session we look at it",
            ]
        );
    }

    #[test]
    fn a_clause_saying_nothing_is_needed_puts_nothing_off() {
        assert!(later_lines("Nothing is needed until later.").is_empty());
        assert!(later_lines("No action needed until next time").is_empty());
        assert!(later_lines("Next: nothing is needed from you.").is_empty());
        assert!(later_lines("Later: nothing is needed.").is_empty());
        // the lines that raised FT-336
        assert!(
            later_lines("Nothing right now. Later: photos for the articles, one at a time.")
                .is_empty()
        );
        assert!(later_lines("Nothing. Later: a short scene, yes or no.").is_empty());
    }

    #[test]
    fn a_promise_beside_nothing_needed_still_warns() {
        for line in [
            "Nothing needed from you and I will do it tomorrow",
            "Nothing is needed but we'll fix it next time",
            "Nothing needed so I will look later",
            "Nothing. Later: I'll fix the bell.",
            "Nothing is needed now. I'll fix the bell tomorrow.",
            "Nothing needed from you; will do the migration tomorrow.",
            "No action needed, I will do the rest next session.",
            "TODO: rotate the key. Nothing is needed from Flynn.",
            "We changed nothing. Needed: redo it tomorrow.",
            "Nothing is needed now, I will look later.",
            "Nothing is needed - will do it later",
            "I will do what is needed later",
        ] {
            assert_eq!(later_lines(line), vec![line], "{line}");
        }
    }

    #[test]
    fn words_inside_other_words_do_not_count() {
        assert!(later_lines("Wrote a translater and a todos list, nothing to do").is_empty());
        assert!(later_lines("nothing said about next week").is_empty());
    }

    #[test]
    fn the_message_lists_lines_and_says_what_to_do() {
        let m = later_message(&["a tomorrow".to_owned(), "b later".to_owned()]);
        assert!(
            m.contains("\"a tomorrow\"") && m.contains("\"b later\""),
            "{m}"
        );
        assert!(m.contains("open_loop with a due date"), "{m}");
    }

    #[test]
    fn date_of_reads_the_day() {
        assert_eq!(date_of(0), "1970-01-01");
        assert_eq!(date_of(1_796_558_400_000), "2026-12-06");
    }
}
