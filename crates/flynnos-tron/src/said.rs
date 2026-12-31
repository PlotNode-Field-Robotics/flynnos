//! What the owner said, kept as data beside a comment (FT-1913).
//!
//! Two things put a `said` structure into the receipt (the journal record's
//! free-form part) of the batch that writes a comment:
//!
//! - a plain comment that an agent starts with `Flynn YYYY-MM-DD HH:MM: "..."`
//!   ([`habit`]): the quoted words and the time, with no question;
//! - the `relay_answer` op ([`relay`]): the questions, what was recommended,
//!   what he chose and his words. The server writes the comment's text from
//!   them, so the text and the structure are the same words.
//!
//! The receipt keys are `said` and, for `relay_answer`, `ask`: lists whose
//! entries name their comment by `at`, its place among the batch's comments.
//! The ledger record format does not change.
//!
//! Time: `said_at` is the wall clock of the owner's home zone, stored as
//! written with no offset. The writer has no time zone of its own, and the
//! receipt already holds the instant the words were recorded.

use crate::principal::{Principal, Role};
use flynnos_items::schema::Problem;
use flynnos_items::store::has_visible;
use serde_json::{Map, Value, json};

/// The op's name.
pub const RELAY_OP: &str = "relay_answer";
/// How his words reached the record: an agent typed them.
pub const RELAYED: &str = "relayed";
/// The longest `words` of a `relay_answer`.
pub const MAX_WORDS_CHARS: usize = 400;
/// The longest question and the longest reason.
pub const MAX_LINE_CHARS: usize = 200;
/// The most questions one `relay_answer` carries (RL-2 rounds).
pub const MAX_QUESTIONS: usize = 8;
const MAX_CHOICES: usize = 8;
/// What a reader shows as a new line.
const LINE_BREAKS: [char; 7] = [
    '\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
];
/// What a yes unblocks, as a question's optional `gate`: a closed list, so
/// answers can be grouped later.
const GATES: &[&str] = &[
    "merge",
    "deploy",
    "restart_service",
    "install",
    "config_change",
    "limit_change",
    "close_as",
    "ui_look",
    "design_choice",
    "rule_change",
    "ci_change",
    "scope_cut",
    "buy",
    "delete",
    "reboot",
    "power",
    "other",
];

/// Whether `op` is written as a comment and nothing else.
pub(crate) fn is_comment_op(op: &Value) -> bool {
    matches!(
        op.get("op").and_then(Value::as_str),
        Some("comment" | RELAY_OP)
    )
}

/// Only an agent relays: the owner's own typing is not relayed, and a
/// connector's text is outside data that must never read as his words.
fn relays(who: &Principal) -> bool {
    matches!(
        who.role(),
        Role::Agent | Role::FormAgent | Role::AcceptAgent
    )
}

/// `YYYY-MM-DDTHH:MM` of a date and time that exist, else `None`.
fn wall_clock(date: &str, time: &str) -> Option<String> {
    let digits = |s: &str, shape: &str| {
        s.len() == shape.len()
            && s.bytes().zip(shape.bytes()).all(|(c, p)| {
                if p == b'0' {
                    c.is_ascii_digit()
                } else {
                    c == p
                }
            })
    };
    if !digits(date, "0000-00-00") || !digits(time, "00:00") {
        return None;
    }
    let n = |s: &str| s.parse::<u32>().ok();
    let (year, month, day) = (n(&date[..4])?, n(&date[5..7])?, n(&date[8..])?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    (day >= 1 && day <= days && n(&time[..2])? < 24 && n(&time[3..])? < 60)
        .then(|| format!("{date}T{time}"))
}

const QUOTES: [char; 3] = ['"', '“', '”'];

/// The length in bytes of the quote that `open` began at the start of `rest`:
/// up to the quote that closes it, words quoted inside it included. `None`
/// when that is not certain: no closing quote in the paragraph, quotes inside
/// that do not pair up, or another quote after the closing one (two quotes,
/// or a stray mark such as an inch sign). A fragment could say the opposite of
/// what he said, so then nothing is read.
fn quoted(rest: &str, open: char) -> Option<usize> {
    let end = [rest.find("\n\n"), rest.find("\r\n\r\n")]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(rest.len());
    let paragraph = &rest[..end];
    let mut depth = 1u32;
    let mut prev = open;
    let mut chars = paragraph.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let next = chars.peek().map(|(_, n)| *n);
        // +1 opens a quote inside, -1 closes one, 0 is ordinary text
        let step = match (open, c) {
            ('“', '“') => 1,
            ('“', '”') => -1,
            ('"', '"') => {
                if (prev.is_whitespace() || "([{/-—\"".contains(prev))
                    && next.is_some_and(|n| !n.is_whitespace() && !".,;:!?)]}".contains(n))
                {
                    1
                } else if !prev.is_whitespace() && !next.is_some_and(char::is_alphanumeric) {
                    -1
                } else {
                    0
                }
            }
            _ => 0,
        };
        if step > 0 {
            depth += 1;
        } else if step < 0 {
            depth -= 1;
            if depth == 0 {
                return (!paragraph[i + c.len_utf8()..].contains(QUOTES)).then_some(i);
            }
        }
        prev = c;
    }
    None
}

/// The receipt's marker for a plain comment that starts
/// `Flynn YYYY-MM-DD HH:MM: "` (straight or curly quotes): the time of the
/// prefix and `span`, the bytes of the body his quoted words are. The words
/// are not stored again. Anything else, a prefix that is only nearly right
/// included, is an ordinary comment.
pub(crate) fn habit(body: &str) -> Option<Value> {
    let rest = body.strip_prefix("Flynn ")?;
    let (date, rest) = (rest.get(..10)?, rest.get(10..)?.strip_prefix(' ')?);
    let (time, rest) = (rest.get(..5)?, rest.get(5..)?.strip_prefix(": ")?);
    let said_at = wall_clock(date, time)?;
    let open = rest.chars().next().filter(|c| matches!(c, '"' | '“'))?;
    let rest = &rest[open.len_utf8()..];
    let len = quoted(rest, open)?;
    let start = body.len() - rest.len();
    has_visible(&rest[..len])
        .then(|| json!({"said_at": said_at, "label": RELAYED, "span": [start, start + len]}))
}

/// A `relay_answer` read and checked.
#[derive(Clone, Debug)]
pub(crate) struct Relayed {
    /// The `comment` op it is written as.
    pub comment: Value,
    ask: Value,
    said: Value,
}

struct Question {
    n: u64,
    q: String,
    choices: Vec<String>,
    rec: String,
    why: Option<String>,
    gate: Option<&'static str>,
}

struct Check<'a> {
    path: &'a str,
    problems: Vec<Problem>,
}

impl Check<'_> {
    fn bad(&mut self, at: &str, message: impl Into<String>) {
        self.problems.push(Problem::new(
            format!("{}{at}", self.path),
            "invalid_argument",
            message,
        ));
    }

    fn known(&mut self, at: &str, o: &Map<String, Value>, keys: &[&str]) {
        for k in o.keys().filter(|k| !keys.contains(&k.as_str())) {
            self.bad(
                &format!("{at}/{k}"),
                format!("unknown property {k}; it takes {}", keys.join(", ")),
            );
        }
    }

    /// One line of visible text, at most `max` characters.
    fn line(&mut self, at: &str, v: Option<&Value>, max: usize) -> Option<String> {
        match v.and_then(Value::as_str) {
            Some(s)
                if has_visible(s)
                    && s.chars().count() <= max
                    && !s
                        .chars()
                        .any(|c| c.is_control() || LINE_BREAKS.contains(&c)) =>
            {
                Some(s.to_owned())
            }
            _ => {
                self.bad(at, format!("one line of 1 to {max} characters"));
                None
            }
        }
    }

    /// `n`: a whole number from 1 to [`MAX_QUESTIONS`].
    fn number(&mut self, at: &str, v: Option<&Value>) -> Option<u64> {
        let n = v
            .and_then(Value::as_u64)
            .filter(|n| (1..=MAX_QUESTIONS as u64).contains(n));
        if n.is_none() {
            self.bad(at, format!("n is a number from 1 to {MAX_QUESTIONS}"));
        }
        n
    }

    fn choices(&mut self, at: &str, v: Option<&Value>) -> Option<Vec<String>> {
        let Some(v) = v else {
            return Some(vec!["yes".into(), "no".into()]);
        };
        let list = v.as_array().map(Vec::as_slice).unwrap_or_default();
        if !(2..=MAX_CHOICES).contains(&list.len()) {
            self.bad(at, format!("choices is a list of 2 to {MAX_CHOICES} texts"));
            return None;
        }
        let mut out: Vec<String> = Vec::new();
        for (i, c) in list.iter().enumerate() {
            let at = format!("{at}/{i}");
            let c = self.line(&at, Some(c), MAX_LINE_CHARS)?;
            if c == "none" || c == "other" {
                self.bad(&at, format!("{c:?} is reserved and cannot be a choice"));
                return None;
            }
            if out.contains(&c) {
                self.bad(&at, "this choice is listed twice");
                return None;
            }
            out.push(c);
        }
        Some(out)
    }

    fn question(&mut self, at: &str, v: &Value) -> Option<Question> {
        let Some(o) = v.as_object() else {
            self.bad(at, "a question is {n, q, choices, rec, why, gate}");
            return None;
        };
        self.known(at, o, &["n", "q", "choices", "rec", "why", "gate"]);
        let n = self.number(&format!("{at}/n"), o.get("n"));
        let q = self.line(&format!("{at}/q"), o.get("q"), MAX_LINE_CHARS);
        let choices = self.choices(&format!("{at}/choices"), o.get("choices"));
        let why = match o.get("why") {
            None => None,
            Some(w) => Some(self.line(&format!("{at}/why"), Some(w), MAX_LINE_CHARS)?),
        };
        let gate = match o.get("gate") {
            None => None,
            Some(g) => {
                let known = GATES.iter().find(|k| g.as_str() == Some(**k));
                if known.is_none() {
                    self.bad(
                        &format!("{at}/gate"),
                        format!("gate is one of {}, or left out", GATES.join(", ")),
                    );
                    return None;
                }
                known.copied()
            }
        };
        let choices = choices?;
        let rec = o.get("rec").and_then(Value::as_str);
        let Some(rec) = rec.filter(|r| *r == "none" || choices.iter().any(|c| c == r)) else {
            self.bad(
                &format!("{at}/rec"),
                format!(
                    "rec is one of the choices ({}) or \"none\"",
                    choices.join(", ")
                ),
            );
            return None;
        };
        Some(Question {
            n: n?,
            q: q?,
            rec: rec.to_owned(),
            why,
            gate,
            choices,
        })
    }

    fn questions(&mut self, v: Option<&Value>) -> Vec<Question> {
        let list = v
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        if !(1..=MAX_QUESTIONS).contains(&list.len()) {
            self.bad(
                "/qs",
                format!("qs holds the 1 to {MAX_QUESTIONS} questions he was asked"),
            );
            return Vec::new();
        }
        let mut out: Vec<Question> = Vec::new();
        for (i, v) in list.iter().enumerate() {
            let Some(q) = self.question(&format!("/qs/{i}"), v) else {
                continue;
            };
            if out.iter().any(|x| x.n == q.n) {
                self.bad(&format!("/qs/{i}/n"), "two questions have this number");
                continue;
            }
            out.push(q);
        }
        out
    }

    /// The choice made per question number.
    fn answers(&mut self, v: Option<&Value>, qs: &[Question]) -> Vec<(u64, String)> {
        let list = v
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        if !(1..=MAX_QUESTIONS).contains(&list.len()) {
            self.bad("/answers", "answers is a list of {n, choice}, at least one");
            return Vec::new();
        }
        let mut out: Vec<(u64, String)> = Vec::new();
        for (i, a) in list.iter().enumerate() {
            let at = format!("/answers/{i}");
            let Some(o) = a.as_object() else {
                self.bad(&at, "an answer is {n, choice}");
                continue;
            };
            self.known(&at, o, &["n", "choice"]);
            let Some(n) = self.number(&format!("{at}/n"), o.get("n")) else {
                continue;
            };
            let Some(q) = qs.iter().find(|q| q.n == n) else {
                self.bad(&format!("{at}/n"), format!("qs has no question {n}"));
                continue;
            };
            let choice = o.get("choice").and_then(Value::as_str);
            let Some(choice) = choice.filter(|c| *c == "other" || q.choices.iter().any(|x| x == c))
            else {
                self.bad(
                    &format!("{at}/choice"),
                    format!(
                        "question {n} offers {}; send one of them, or \"other\"",
                        q.choices.join(", ")
                    ),
                );
                continue;
            };
            if out.iter().any(|(m, _)| *m == n) {
                self.bad(&format!("{at}/n"), "this question is answered twice");
                continue;
            }
            out.push((n, choice.to_owned()));
        }
        out
    }
}

/// The text of the comment: what he was asked and what he answered.
fn text(qs: &[Question], answers: &[(u64, String)], words: &str, said_at: &str) -> String {
    // his words stay on the first line, so that they cannot pass for a
    // question, an answer or a second quote; the receipt keeps them as sent
    let words = words.replace("\r\n", " ").replace(LINE_BREAKS, " ");
    let mut t = format!(
        "Flynn {}: \"{words}\" (relayed by an agent)",
        said_at.replace('T', " ")
    );
    for q in qs {
        t.push_str(&format!("\n{}. {}", q.n, q.q));
        if q.choices != ["yes", "no"] {
            t.push_str(&format!("\n   Choices: {}", q.choices.join(" | ")));
        }
        t.push_str(&format!("\n   Recommended: {}", q.rec));
        if let Some(why) = &q.why {
            t.push_str(&format!(" ({why})"));
        }
        let choice = answers.iter().find(|(n, _)| *n == q.n);
        t.push_str(&format!(
            "\n   Chosen: {}",
            choice.map_or("not answered", |(_, c)| c)
        ));
    }
    t
}

/// Read one `relay_answer` op at `path`, or say everything wrong with it. The
/// item `about` names is checked as any comment's is, by the caller.
pub(crate) fn relay(who: &Principal, op: &Value, path: &str) -> Result<Relayed, Vec<Problem>> {
    if !relays(who) {
        return Err(vec![Problem::new(
            format!("{path}/op"),
            "not_permitted",
            "relay_answer is an agent writing down what the owner said; it is not for this caller",
        )]);
    }
    let mut c = Check {
        path,
        problems: Vec::new(),
    };
    let empty = Map::new();
    let o = op.as_object().unwrap_or(&empty);
    c.known("", o, &["op", "about", "qs", "answers", "words", "said_at"]);
    let about = o.get("about").and_then(Value::as_str).unwrap_or("");
    if about.is_empty() {
        c.bad("/about", "about is the id of the ticket the answer is on");
    }
    let qs = c.questions(o.get("qs"));
    let answers = c.answers(o.get("answers"), &qs);
    let words = o.get("words").and_then(Value::as_str).unwrap_or("");
    let chars = words.chars().count();
    if !has_visible(words) {
        c.bad("/words", "words is what he said, in his own words");
    } else if chars > MAX_WORDS_CHARS {
        c.bad(
            "/words",
            format!(
                "words is {chars} characters and the most is {MAX_WORDS_CHARS}: keep only the deciding sentences of what he said"
            ),
        );
    }
    let said_at = o
        .get("said_at")
        .and_then(Value::as_str)
        .and_then(|s| s.split_once('T'))
        .and_then(|(date, time)| wall_clock(date, time));
    if said_at.is_none() {
        c.bad(
            "/said_at",
            "said_at is his home clock when he said it, as YYYY-MM-DDTHH:MM with no offset",
        );
    }
    let (Some(said_at), true) = (said_at, c.problems.is_empty()) else {
        return Err(c.problems);
    };
    let body = text(&qs, &answers, words, &said_at);
    if body.chars().count() > crate::interim::MAX_INLINE_COMMENT_CHARS {
        c.bad(
            "/qs",
            format!(
                "the comment would be over {} characters: shorten the questions, choices or reasons, or send two relay_answer ops",
                crate::interim::MAX_INLINE_COMMENT_CHARS
            ),
        );
        return Err(c.problems);
    }
    let answered: Vec<Value> = answers
        .iter()
        .map(|(n, choice)| {
            // every answer names a question: checked above
            let rec = qs.iter().find(|q| q.n == *n).map_or("none", |q| &q.rec);
            let followed = (rec != "none").then(|| rec == choice);
            json!({"n": n, "choice": choice, "followed": followed})
        })
        .collect();
    let asked: Vec<Value> = qs
        .iter()
        .map(|q| {
            let mut v = json!({"n": q.n, "q": q.q, "choices": q.choices, "rec": q.rec});
            if let Some(why) = &q.why {
                v["why"] = json!(why);
            }
            if let Some(gate) = q.gate {
                v["gate"] = json!(gate);
            }
            v
        })
        .collect();
    Ok(Relayed {
        comment: json!({"op": "comment", "id": about, "body": body}),
        ask: json!({"about": about, "qs": asked}),
        said: json!({"words": words, "said_at": said_at, "label": RELAYED, "answers": answered}),
    })
}

/// Put into the journal record `blob` what `comments` (item, body) say he
/// said. `relayed` holds the `relay_answer`s among them, each with its place
/// in `comments`; any other comment of an agent is read for [`habit`].
pub(crate) fn record(
    blob: &mut Value,
    who: &Principal,
    comments: &[(u64, String)],
    relayed: &[(usize, Relayed)],
) {
    if !relays(who) {
        return;
    }
    let at = |i: usize, v: &Value| {
        let mut v = v.clone();
        v["at"] = json!(i);
        v
    };
    let mut said = Vec::new();
    let mut ask = Vec::new();
    for (i, (_, body)) in comments.iter().enumerate() {
        match relayed.iter().find(|(k, _)| *k == i) {
            Some((_, r)) => {
                said.push(at(i, &r.said));
                ask.push(at(i, &r.ask));
            }
            None => said.extend(habit(body).map(|h| at(i, &h))),
        }
    }
    if !said.is_empty() {
        blob["said"] = Value::Array(said);
    }
    if !ask.is_empty() {
        blob["ask"] = Value::Array(ask);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quote_is_read_whole_or_not_at_all() {
        let words = |quoted: &str| {
            let body = format!("Flynn 2026-03-09 17:29: {quoted}");
            habit(&body).map(|h| {
                let at = |i: usize| h["span"][i].as_u64().unwrap() as usize;
                body[at(0)..at(1)].to_owned()
            })
        };
        for (quoted, inside) in [
            (r#""yes""#, "yes"),
            (
                r#""do not use the "delete" button""#,
                r#"do not use the "delete" button"#,
            ),
            (
                r#""press "delete", then stop". Done."#,
                r#"press "delete", then stop"#,
            ),
            (
                r#""the button marked "stop"""#,
                r#"the button marked "stop""#,
            ),
            (r#"""stop" is the word""#, r#""stop" is the word"#),
            ("\"one\ntwo\" (noted)", "one\ntwo"),
            ("\"go\"\n\nThe \"new\" page is up.", "go"),
            (
                "“do not use the “delete” button”",
                "do not use the “delete” button",
            ),
            (r#"“the "old" one” then"#, r#"the "old" one"#),
        ] {
            assert_eq!(words(quoted).as_deref(), Some(inside), "{quoted}");
        }
        for unsure in [
            r#""yes" then "no""#,
            r#""use the 5" pipe""#,
            r#""keep the "old one""#,
            r#""no closing quote"#,
            "\"first\n\nsecond\"",
            "“mixed\"",
            "\"  \"",
            "yes",
        ] {
            assert_eq!(words(unsure), None, "{unsure}");
        }
    }

    #[test]
    fn only_an_agents_words_are_read_as_his() {
        let list = vec![(1, "Flynn 2028-02-29 00:00: \"go\"".to_owned())];
        let lifted = |who: &Principal| {
            let mut blob = json!({});
            record(&mut blob, who, &list, &[]);
            blob.get("said").is_some()
        };
        assert!(lifted(&Principal::mcp("a", "s")));
        assert!(!lifted(&Principal::human("p", "s")));
        assert!(!lifted(&Principal::connector("c", "s")));
        let op = json!({"op": RELAY_OP});
        let refused = relay(&Principal::connector("c", "s"), &op, "/ops/0").unwrap_err();
        assert_eq!(refused[0].code, "not_permitted");
    }
}
