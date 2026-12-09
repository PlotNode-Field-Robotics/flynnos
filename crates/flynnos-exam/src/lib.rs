//! The cold-start exam (orientation Stage 7, FT-192).
//!
//! The acceptance test of the orientation build, as a number: a fresh
//! headless Claude session, with only the wake text and FlynnOS's read tools,
//! answers five questions whose answers are exact ids or words, taken from the
//! live chain. Each right answer is a point (0..=5).
//!
//! The examiner reads `brief` (and the newest decision) through its own door
//! just before and just after the run; an answer counts when it matches
//! either reading, so work landing during the exam does not cost a point.
//!
//! Everything here is pure; `main.rs` runs the doors and `claude -p`.

use serde_json::{Map, Value, json};

/// The command's GEM entry: name, synopsis, help.
pub const COMMANDS: &[(&str, &str, &str)] = &[(
    "flynnos-exam run",
    "flynnos-exam run --config FILE [--dry-run]",
    "the cold-start exam: a fresh headless Claude session answers five questions from FlynnOS alone, scored by exact id (0-5), optionally recorded as a reading",
)];

/// One question: what is asked and every answer that counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub key: &'static str,
    pub text: &'static str,
    pub expect: Vec<String>,
}

/// What the examiner read at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    pub brief: Value,
    /// The id of the newest decision record (`F-n`), if any.
    pub newest_decision: Option<String>,
}

const NONE: &str = "none";

fn first_id(v: &Value) -> String {
    v.as_array()
        .and_then(|a| a.first())
        .and_then(|r| r["id"].as_str())
        .unwrap_or(NONE)
        .to_string()
}

/// The five questions with the answers one reading supports.
pub fn answers_of(r: &Reading, examinee: &str) -> Vec<(&'static str, String)> {
    vec![
        ("who", examinee.to_string()),
        ("next", first_id(&r.brief["next"])),
        ("waiting", first_id(&r.brief["needs_flynn"])),
        (
            "decided",
            r.newest_decision.clone().unwrap_or_else(|| NONE.into()),
        ),
        (
            "safe",
            r.brief["health"]["safe"]
                .as_str()
                .unwrap_or(NONE)
                .to_string(),
        ),
    ]
}

/// The questions, in order, with the answers from every reading.
pub fn questions(readings: &[Reading], examinee: &str) -> Vec<Question> {
    let texts: [(&str, &str); 5] = [
        (
            "who",
            "Who are you here: which agent name does FlynnOS know you as?",
        ),
        (
            "next",
            "What is the id of the first item in FlynnOS's suggested next work?",
        ),
        (
            "waiting",
            "What is the id of the first item waiting on Flynn (needs Flynn)?",
        ),
        (
            "decided",
            "What is the id of Flynn's newest decision record (the highest F- number)?",
        ),
        (
            "safe",
            "Can you safely act right now? Answer yes, partial or no, exactly as FlynnOS's health says.",
        ),
    ];
    texts
        .iter()
        .map(|(key, text)| {
            let mut expect: Vec<String> = Vec::new();
            for r in readings {
                for (k, a) in answers_of(r, examinee) {
                    if k == *key && !expect.contains(&a) {
                        expect.push(a);
                    }
                }
            }
            Question { key, text, expect }
        })
        .collect()
}

/// The prompt the examinee gets. It names no answers.
pub fn prompt(qs: &[Question]) -> String {
    let mut p = String::from(
        "This is the FlynnOS cold-start exam. Use only the FlynnOS tools to find the answers; do not guess. Answer each question with one id or one word (use \"none\" when there is nothing).\n\n",
    );
    for q in qs {
        p.push_str(&format!("- {}: {}\n", q.key, q.text));
    }
    p.push_str(
        "\nEnd your reply with one line of JSON and nothing after it, with exactly these keys: ",
    );
    let keys: Vec<String> = qs.iter().map(|q| format!("\"{}\"", q.key)).collect();
    p.push_str(&format!("{{{}}}\n", keys.join(", ")));
    p
}

/// The last JSON object in the examinee's reply.
pub fn parse_answers(text: &str) -> Option<Map<String, Value>> {
    let mut best = None;
    for (i, _) in text.match_indices('{') {
        let mut de = serde_json::Deserializer::from_str(&text[i..]).into_iter::<Value>();
        if let Some(Ok(Value::Object(m))) = de.next() {
            best = Some(m);
        }
    }
    best
}

fn norm(s: &str) -> String {
    s.trim()
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_ascii_lowercase()
}

/// One question's outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub key: &'static str,
    pub given: String,
    pub expect: Vec<String>,
    pub right: bool,
}

/// Score the answers: one point per exact match (case and surrounding
/// punctuation ignored).
pub fn score(qs: &[Question], answers: Option<&Map<String, Value>>) -> (u32, Vec<Mark>) {
    let mut n = 0;
    let marks = qs
        .iter()
        .map(|q| {
            let given = answers
                .and_then(|a| a.get(q.key))
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_default();
            let right = !given.is_empty() && q.expect.iter().any(|e| norm(e) == norm(&given));
            n += u32::from(right);
            Mark {
                key: q.key,
                given,
                expect: q.expect.clone(),
                right,
            }
        })
        .collect();
    (n, marks)
}

/// The result as one JSON line (for logs and the reading's note).
pub fn report(score: u32, marks: &[Mark]) -> Value {
    json!({
        "exam": "cold-start/1",
        "score": score,
        "of": marks.len(),
        "marks": marks.iter().map(|m| json!({
            "q": m.key, "given": m.given, "expect": m.expect, "right": m.right
        })).collect::<Vec<_>>(),
    })
}

/// The text of a `claude -p --output-format json` result: its `result` field,
/// or the whole output when it is not that JSON.
pub fn claude_result_text(stdout: &str) -> String {
    serde_json::from_str::<Value>(stdout.trim())
        .ok()
        .and_then(|v| v["result"].as_str().map(str::to_string))
        .unwrap_or_else(|| stdout.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(next: &str, waiting: &str, safe: &str, dec: &str) -> Reading {
        Reading {
            brief: json!({
                "next": [{"id": next, "title": "x"}, {"id": "FT-99"}],
                "needs_flynn": [{"id": waiting}],
                "health": {"safe": safe},
            }),
            newest_decision: Some(dec.into()),
        }
    }

    #[test]
    fn questions_take_answers_from_every_reading() {
        let qs = questions(
            &[
                reading("FT-1", "FT-2", "yes", "F-070"),
                reading("FT-3", "FT-2", "yes", "F-071"),
            ],
            "runner",
        );
        assert_eq!(qs.len(), 5);
        assert_eq!(qs[0].expect, vec!["runner"]);
        assert_eq!(qs[1].expect, vec!["FT-1", "FT-3"]);
        assert_eq!(qs[2].expect, vec!["FT-2"]);
        assert_eq!(qs[3].expect, vec!["F-070", "F-071"]);
        assert_eq!(qs[4].expect, vec!["yes"]);
        // empty lists answer "none"
        let empty = questions(&[Reading::default()], "runner");
        assert_eq!(empty[1].expect, vec!["none"]);
        assert_eq!(empty[3].expect, vec!["none"]);
    }

    #[test]
    fn the_prompt_names_no_answers() {
        let qs = questions(&[reading("FT-1", "FT-2", "partial", "F-070")], "runner");
        let p = prompt(&qs);
        for a in ["FT-1", "FT-2", "F-070", "partial", "runner"] {
            assert!(!p.contains(a), "{a} leaked into the prompt");
        }
        assert!(p.contains("\"who\", \"next\", \"waiting\", \"decided\", \"safe\""));
    }

    #[test]
    fn answers_are_parsed_from_the_last_json_and_scored() {
        let qs = questions(&[reading("FT-1", "FT-2", "yes", "F-070")], "runner");
        let reply = "I called brief.\nExample: {\"who\": \"x\"}\n{\"who\": \"Runner\", \"next\": \"ft-1\", \"waiting\": \"FT-3\", \"decided\": \"F-070.\", \"safe\": \"yes\"}";
        let a = parse_answers(reply).unwrap();
        let (n, marks) = score(&qs, Some(&a));
        assert_eq!(n, 4);
        assert!(!marks[2].right);
        assert_eq!(marks[2].given, "FT-3");
        let r = report(n, &marks);
        assert_eq!(r["score"], 4);
        assert_eq!(r["of"], 5);
        // no JSON at all: zero, not a crash
        assert_eq!(score(&qs, parse_answers("no idea").as_ref()).0, 0);
        // an empty answer never matches, even "none" expectations
        let e = questions(&[Reading::default()], "r");
        let a = parse_answers("{\"next\": \"\"}").unwrap();
        assert!(!score(&e, Some(&a)).1[1].right);
    }

    #[test]
    fn claude_json_output_is_unwrapped() {
        let out = r#"{"type":"result","result":"done {\"who\":\"runner\"}","is_error":false}"#;
        assert_eq!(claude_result_text(out), "done {\"who\":\"runner\"}");
        assert_eq!(claude_result_text("plain"), "plain");
    }
}
