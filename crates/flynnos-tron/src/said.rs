//! What the owner said, kept as data beside a comment (FT-1913).
//!
//! Two things put a `said` structure into the receipt (the journal record's
//! free-form part) of the batch that writes a comment:
//!
//! - a plain comment that an agent starts with `Flynn YYYY-MM-DD HH:MM: "..."`
//!   ([`habit`]): the quoted words and the time, with no question;
//! - the `relay_answer` op ([`relay`]): the questions, what was recommended,
//!   what he chose and his words. The server writes the comments' text from
//!   them, so the text and the structure are the same words. Each answered
//!   question is its own comment, so he can say yes or wrong to each.
//!
//! The receipt keys are `said` and `ask`: lists whose entries name their
//! comment by `at`, its place among the batch's comments. `ask_round` writes
//! the questions alone; `relay_answer` with `to` writes the answers alone. A
//! later `confirm_said` or `dispute_said`, which only a person signed in on
//! the Portal may send, writes a receipt with `label_of`; a label is never
//! edited in place. The ledger record format does not change.
//!
//! Time: `said_at` is the wall clock of the owner's home zone, stored as
//! written with no offset. The writer has no time zone of its own, and the
//! receipt already holds the instant the words were recorded.

use crate::principal::{Principal, Role};
use flynnos_items::model::{Comment, View};
use flynnos_items::schema::Problem;
use flynnos_items::store::has_visible;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// The op's name.
pub const RELAY_OP: &str = "relay_answer";
/// The op that registers a round of questions before he answers.
pub const ASK_OP: &str = "ask_round";
/// The owner's one tap: "yes, I said that".
pub const CONFIRM_OP: &str = "confirm_said";
/// The owner's one tap: "wrong".
pub const DISPUTE_OP: &str = "dispute_said";
/// How his words reached the record: an agent typed them.
pub const RELAYED: &str = "relayed";
/// He picked it in a form his app showed him (only the server's form write).
pub const FORM_YES: &str = "relayed_form_yes";
/// He confirmed it on the Portal.
pub const OWNER_CONFIRMED: &str = "owner_confirmed";
/// He said on the Portal that it is wrong.
pub const DISPUTED: &str = "disputed";
/// The most tickets one round names.
pub const MAX_ABOUT: usize = 20;
const MAX_OUTSIDE: usize = 6;
const MAX_NAME_CHARS: usize = 40;
/// The longest `words` of a `relay_answer`: a short quote of his answer,
/// never a word log (RL-90).
pub const MAX_WORDS_CHARS: usize = 400;
/// The longest question. It is kept whole.
pub const MAX_Q_CHARS: usize = 2000;
/// The longest choice or reason.
pub const MAX_LINE_CHARS: usize = 200;
/// The question lengths tried, longest first, until a comment's text fits.
/// The receipt and the decision record keep the question whole.
const SHOWN_Q: [usize; 4] = [MAX_Q_CHARS, 600, 300, 200];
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
        Some("comment" | RELAY_OP | ASK_OP)
    )
}

/// Whether `op` raises or disputes a label.
pub(crate) fn is_label_op(op: &Value) -> bool {
    matches!(
        op.get("op").and_then(Value::as_str),
        Some(CONFIRM_OP | DISPUTE_OP)
    )
}

/// `cm-N` as N.
fn comment_no(s: &str) -> Option<u64> {
    s.strip_prefix("cm-")?.parse().ok()
}

/// Comment `cm` with its batch's journal blob and its place in that batch (a
/// batch's comments are numbered in a row).
fn placed(v: &View, cm: u64) -> Option<(&Comment, Value, u64)> {
    let found = v.comments.values().flatten().find(|c| c.no == cm)?;
    let first = v
        .comments
        .values()
        .flatten()
        .filter(|c| c.meta.rc == found.meta.rc)
        .map(|c| c.no)
        .min()?;
    Some((
        found,
        v.journal.get(&found.meta.rc)?.blob.parse(),
        cm - first,
    ))
}

fn entry_at<'a>(blob: &'a Value, key: &str, at: u64) -> Option<&'a Value> {
    blob.get(key)?
        .as_array()?
        .iter()
        .find(|e| e["at"].as_u64() == Some(at))
}

/// The `ask` entry of comment `cm` (`{about, weight?, qs}`), if it asked.
pub fn ask_entry(v: &View, cm: u64) -> Option<Value> {
    let (_, blob, at) = placed(v, cm)?;
    entry_at(&blob, "ask", at).cloned()
}

/// The label each comment was last given from the Portal, by comment number.
/// Only a record a signed-in person wrote counts.
pub fn owner_labels(v: &View) -> BTreeMap<u64, String> {
    let mut out = BTreeMap::new();
    // journal numbers rise, so the last record wins
    for j in v.journal.values() {
        if !j.blob.has("label_of")
            || j.blob.str("role").as_deref() != Some("human")
            || j.blob.str("channel").as_deref() != Some("web")
        {
            continue;
        }
        let b = &j.blob.parse();
        let of = &b["label_of"];
        if let (Some(cm), Some(label)) =
            (of["to"].as_str().and_then(comment_no), of["label"].as_str())
        {
            out.insert(cm, label.to_owned());
        }
    }
    out
}

/// A round as it was registered, for the answer that names it.
pub(crate) struct Asked {
    pub entry: Value,
    /// the answers already relayed to it
    pub answered: Vec<(u64, String)>,
}

/// The round comment `cm` asked, on a live item.
pub(crate) fn asked(v: &View, cm: u64) -> Option<Asked> {
    let (c, blob, at) = placed(v, cm)?;
    if v.items.get(&c.item).is_none_or(|i| i.voided) {
        return None;
    }
    let entry = entry_at(&blob, "ask", at)?.clone();
    let to = format!("cm-{cm}");
    let own = entry_at(&blob, "said", at).cloned();
    let later = v
        .journal
        .values()
        .filter_map(|j| match j.blob.get("said") {
            Some(Value::Array(a)) => Some(a),
            _ => None,
        })
        .flatten()
        .filter(|s| s["to"].as_str() == Some(to.as_str()));
    let answered = own
        .into_iter()
        .chain(later)
        .filter_map(|s| match s.get("answers") {
            Some(Value::Array(a)) => Some(a.clone()),
            _ => None,
        })
        .flatten()
        .filter_map(|a| Some((a["n"].as_u64()?, a["choice"].as_str()?.to_owned())))
        .collect();
    Some(Asked { entry, answered })
}

/// Whether `op` is a `relay_answer` of a design-weight round, which writes
/// decision records beside its comments.
pub(crate) fn writes_records(v: &View, op: &Value) -> bool {
    if op.get("op").and_then(Value::as_str) != Some(RELAY_OP) {
        return false;
    }
    match op.get("to").and_then(Value::as_str) {
        Some(to) => comment_no(to)
            .and_then(|cm| ask_entry(v, cm))
            .is_some_and(|a| a["weight"] == "design"),
        None => op.get("weight").and_then(Value::as_str) == Some("design"),
    }
}

/// What the Portal shows of one comment's answer, and the hash a tap is bound
/// to.
pub struct Shown {
    /// His whole words: never cut, or a tap would cover words he did not see.
    pub words: String,
    /// The questions he answered: `n`, `q`, `rec`, `choice`, `followed`.
    pub qs: Vec<Value>,
    /// Of the words, the time he said them and the questions.
    pub hash: String,
}

/// What is shown of a comment with the `said` entry `said`, the `ask` entry
/// its questions are on and the body `body`. `None` when the words cannot be
/// read.
pub fn shown(said: &Value, ask: Option<&Value>, body: &str) -> Option<Shown> {
    let words = match said["words"].as_str() {
        Some(w) => w,
        // a form's answer: he picked, and typed nothing
        None if said["span"].is_null() => "",
        None => {
            let at = |i: usize| usize::try_from(said["span"][i].as_u64()?).ok();
            body.get(at(0)?..at(1)?)?
        }
    };
    let answers = said["answers"].as_array();
    let qs: Vec<Value> = ask
        .and_then(|a| a["qs"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|q| {
            let a = answers?.iter().find(|a| a["n"] == q["n"])?;
            Some(json!({"n": q["n"], "q": q["q"], "rec": q["rec"],
                "choice": a["choice"], "followed": a["followed"]}))
        })
        .collect();
    let all = json!([words, said["said_at"], qs]).to_string();
    Some(Shown {
        words: words.to_owned(),
        hash: flynnos_items::canon::sha256_hex(all.as_bytes()),
        qs,
    })
}

/// The hash of what is shown of comment `cm` as the ledger has it now.
fn shown_hash(v: &View, cm: u64) -> Option<String> {
    let (c, blob, at) = placed(v, cm)?;
    let said = entry_at(&blob, "said", at)?;
    let ask = match said["to"].as_str() {
        Some(to) => comment_no(to).and_then(|n| ask_entry(v, n)),
        None => entry_at(&blob, "ask", at).cloned(),
    };
    shown(said, ask.as_ref(), &c.body).map(|s| s.hash)
}

/// A `confirm_said` or `dispute_said` read: the comment's number and the
/// label it gives. Only a person signed in on the Portal gets past this: an
/// agent can never confirm or dispute the owner's words.
pub(crate) fn label_op(
    who: &Principal,
    v: &View,
    op: &Value,
    path: &str,
) -> Result<(u64, &'static str), Problem> {
    let name = op.get("op").and_then(Value::as_str).unwrap_or("");
    if !crate::rules::is_portal_person(who) {
        return Err(Problem::new(
            format!("{path}/op"),
            "not_permitted",
            format!("{name} is the owner's own tap on the Portal; it is not for this caller"),
        ));
    }
    let bad = |at: &str, message: String| {
        Problem::new(format!("{path}/{at}"), "invalid_argument", message)
    };
    if let Some(k) = op.as_object().and_then(|o| {
        o.keys()
            .find(|k| !["op", "to", "hash"].contains(&k.as_str()))
    }) {
        return Err(bad(
            k,
            format!("unknown property {k}; {name} takes op, to, hash"),
        ));
    }
    let cm = op
        .get("to")
        .and_then(Value::as_str)
        .and_then(comment_no)
        .filter(|cm| {
            placed(v, *cm).is_some_and(|(c, blob, at)| {
                v.items.get(&c.item).is_some_and(|i| !i.voided)
                    && entry_at(&blob, "said", at).is_some()
            })
        })
        .ok_or_else(|| bad("to", "to is a comment that keeps his words, as cm-7".into()))?;
    // the Portal sends the hash of what it showed: a tap never covers other text
    if let Some(hash) = op.get("hash")
        && hash.as_str() != shown_hash(v, cm).as_deref()
    {
        return Err(bad(
            "hash",
            format!("cm-{cm} is not the text that was shown; look again"),
        ));
    }
    let label = if name == CONFIRM_OP {
        OWNER_CONFIRMED
    } else {
        DISPUTED
    };
    Ok((cm, label))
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

/// One comment of a `relay_answer` or an `ask_round`, read and checked.
#[derive(Clone, Debug)]
pub(crate) struct Relayed {
    /// The `comment` op it is written as.
    pub comment: Value,
    /// the question, unless it was registered earlier
    ask: Option<Value>,
    /// the answer; `None` for a round just asked
    said: Option<Value>,
    /// the whole text to show him, for a round just asked
    show: Option<String>,
    /// every ticket the round names
    pub about: Vec<String>,
    /// the `create` op of the decision record of a design-weight answer
    pub record: Option<Value>,
}

impl Relayed {
    /// The text to show him, for a round just asked.
    pub(crate) fn to_show(&self) -> Option<&str> {
        self.show.as_deref()
    }
}

struct Question {
    n: u64,
    q: String,
    choices: Vec<String>,
    rec: String,
    why: Option<String>,
    gate: Option<&'static str>,
    /// each outside AI's pick, by name
    pos: Option<Value>,
}

impl Question {
    fn to_json(&self) -> Value {
        let mut v = json!({"n": self.n, "q": self.q, "choices": self.choices, "rec": self.rec});
        if let Some(why) = &self.why {
            v["why"] = json!(why);
        }
        if let Some(gate) = self.gate {
            v["gate"] = json!(gate);
        }
        if let Some(pos) = &self.pos {
            v["pos"] = pos.clone();
        }
        v
    }

    /// One read back from a receipt, which this module wrote.
    fn from_json(v: &Value) -> Option<Question> {
        let text = |k: &str| v[k].as_str().map(str::to_owned);
        Some(Question {
            n: v["n"].as_u64()?,
            q: text("q")?,
            choices: v["choices"]
                .as_array()?
                .iter()
                .filter_map(|c| c.as_str().map(str::to_owned))
                .collect(),
            rec: text("rec")?,
            why: text("why"),
            gate: GATES.iter().find(|k| v["gate"] == **k).copied(),
            pos: v.get("pos").cloned(),
        })
    }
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
            self.bad(at, "a question is {n, q, choices, rec, why, gate, pos}");
            return None;
        };
        self.known(at, o, &["n", "q", "choices", "rec", "why", "gate", "pos"]);
        let n = self.number(&format!("{at}/n"), o.get("n"));
        let q = self.line(&format!("{at}/q"), o.get("q"), MAX_Q_CHARS);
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
        let pos = match o.get("pos") {
            None => None,
            Some(p) => Some(self.outside(&format!("{at}/pos"), p, &choices)?),
        };
        Some(Question {
            n: n?,
            q: q?,
            rec: rec.to_owned(),
            why,
            gate,
            pos,
            choices,
        })
    }

    /// `pos`: name to the choice that outside AI picked.
    fn outside(&mut self, at: &str, v: &Value, choices: &[String]) -> Option<Value> {
        let ok = v.as_object().is_some_and(|m| {
            (1..=MAX_OUTSIDE).contains(&m.len())
                && m.iter().all(|(name, pick)| {
                    has_visible(name)
                        && name.chars().count() <= MAX_NAME_CHARS
                        && pick
                            .as_str()
                            .is_some_and(|p| p == "none" || choices.iter().any(|c| c == p))
                })
        });
        if !ok {
            self.bad(
                at,
                format!(
                    "pos is 1 to {MAX_OUTSIDE} names, each with the choice it picked or \"none\""
                ),
            );
            return None;
        }
        Some(v.clone())
    }

    /// `weight`: small or design.
    fn weight(&mut self, v: Option<&Value>) -> Option<&'static str> {
        match v.and_then(Value::as_str) {
            Some("small") => Some("small"),
            Some("design") => Some("design"),
            _ => {
                self.bad("/weight", "weight is \"small\" or \"design\"");
                None
            }
        }
    }

    /// `ask_round`'s `about`: 1 to [`MAX_ABOUT`] ticket ids.
    fn about(&mut self, v: Option<&Value>) -> Vec<String> {
        let list = v
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        if !(1..=MAX_ABOUT).contains(&list.len()) {
            self.bad(
                "/about",
                format!("about is a list of the 1 to {MAX_ABOUT} tickets that wait on the answer"),
            );
            return Vec::new();
        }
        let mut out: Vec<String> = Vec::new();
        for (i, v) in list.iter().enumerate() {
            match v.as_str().filter(|s| !s.is_empty()) {
                Some(s) if !out.iter().any(|x| x == s) => out.push(s.to_owned()),
                _ => self.bad(&format!("/about/{i}"), "a ticket id, named once"),
            }
        }
        out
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

/// `s` in at most `max` characters, ending in `mark` when some was left off.
fn shorten(s: &str, max: usize, mark: &str) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let kept = max.saturating_sub(mark.chars().count());
    s.chars().take(kept).chain(mark.chars()).collect()
}

/// The mark on a text cut in a comment on `item`: the call that reads it whole.
fn cut_mark(item: &str) -> String {
    format!(" [cut: get @said/whole/{item}]")
}

/// The first text `render` gives, at the [`SHOWN_Q`] lengths, that fits one
/// comment; else the shortest, which [`too_long`] refuses.
fn fit(render: impl Fn(usize) -> String) -> String {
    let mut body = String::new();
    for q in SHOWN_Q {
        body = render(q);
        if body.chars().count() <= crate::interim::MAX_INLINE_COMMENT_CHARS {
            break;
        }
    }
    body
}

/// One question's lines, the recommendation with it; the question in at most
/// `max` characters.
fn lines(t: &mut String, q: &Question, max: usize, mark: &str) {
    t.push_str(&format!("\n{}. {}", q.n, shorten(&q.q, max, mark)));
    if q.choices != ["yes", "no"] {
        t.push_str(&format!("\n   Choices: {}", q.choices.join(" | ")));
    }
    t.push_str(&format!("\n   Recommended: {}", q.rec));
    if let Some(why) = &q.why {
        t.push_str(&format!(" ({why})"));
    }
}

/// The text of an `ask_round` comment: what he is to be shown.
fn ask_text(qs: &[Question], max: usize, mark: &str) -> String {
    let mut t = "Questions for Flynn:".to_owned();
    for q in qs {
        lines(&mut t, q, max, mark);
    }
    t
}

/// The text of one answer's comment: what he was asked and what he answered
/// (`choice` `None`: not answered). `words` is `None` only for a form's
/// answer, where he typed nothing.
fn text(
    qs: &[(&Question, Option<&str>)],
    words: Option<&str>,
    said_at: &str,
    q_max: usize,
    mark: &str,
) -> String {
    let at = said_at.replace('T', " ");
    let mut t = match words {
        // his words stay on the first line, so that they cannot pass for a
        // question, an answer or a second quote; the receipt keeps them as sent
        Some(words) => {
            let words = words.replace("\r\n", " ").replace(LINE_BREAKS, " ");
            format!("Flynn {at}: \"{words}\" (relayed by an agent)")
        }
        None => format!("Flynn {at}: answered in a form"),
    };
    for (q, choice) in qs {
        lines(&mut t, q, q_max, mark);
        t.push_str(&format!(
            "\n   Chosen: {}",
            choice.unwrap_or("not answered")
        ));
    }
    t
}

/// The most a decision record's title and question fields hold.
const TITLE_CHARS: usize = 200;
const QUESTION_CHARS: usize = 1000;

/// The decision record of one answered design-level question, from what was
/// asked and relayed: nothing is typed twice.
fn decision(q: &Question, choice: &str, words: Option<&str>, said_at: &str, from: &str) -> Value {
    // `other` is none of the options, so nothing is decided yet
    let status = if choice == "other" {
        "discussing"
    } else {
        "decided"
    };
    // the fields are short; a long question is whole in the body
    let title = shorten(&q.q, TITLE_CHARS, " [cut]");
    let mut f = json!({"title": title, "question": shorten(&q.q, QUESTION_CHARS, " [cut: see body]"),
        "options": q.choices, "status": status, "source": from});
    if title != q.q {
        f["body"] = json!(format!("The whole question:\n\n{}", q.q));
    }
    if choice != "other" {
        f["outcome"] = json!(choice);
        f["decided_at"] = json!(said_at.get(..10).unwrap_or(said_at));
    }
    if let Some(words) = words {
        f["words"] = json!(words);
        f["words_label"] = json!(RELAYED);
    }
    json!({"op": "create", "kind": "decision", "fields": f})
}

/// Refuse a comment that would be too long.
fn too_long(c: &mut Check<'_>, body: &str, op: &str) {
    if body.chars().count() > crate::interim::MAX_INLINE_COMMENT_CHARS {
        c.bad(
            "/qs",
            format!(
                "the comment would be over {} characters: shorten the questions, choices or reasons, or send two {op} ops",
                crate::interim::MAX_INLINE_COMMENT_CHARS
            ),
        );
    }
}

fn not_for(path: &str, op: &str) -> Vec<Problem> {
    vec![Problem::new(
        format!("{path}/op"),
        "not_permitted",
        format!("{op} is an agent writing down what was said; it is not for this caller"),
    )]
}

/// Read one `ask_round` op at `path`, or say everything wrong with it.
pub(crate) fn ask(who: &Principal, op: &Value, path: &str) -> Result<Relayed, Vec<Problem>> {
    if !relays(who) {
        return Err(not_for(path, ASK_OP));
    }
    let mut c = Check {
        path,
        problems: Vec::new(),
    };
    let empty = Map::new();
    let o = op.as_object().unwrap_or(&empty);
    c.known("", o, &["op", "about", "weight", "qs", "form"]);
    // the form goes through the server's own handler, which takes it off
    if o.get("form").is_some_and(|f| f != &json!(false)) {
        c.problems.push(Problem::new(
            format!("{path}/form"),
            "not_supported",
            "a form is switched off here: send ask_round without form and relay his answer",
        ));
    }
    let about = c.about(o.get("about"));
    let weight = c.weight(o.get("weight"));
    let qs = c.questions(o.get("qs"));
    let mark = cut_mark(about.first().map_or("", String::as_str));
    let body = fit(|max| ask_text(&qs, max, &mark));
    too_long(&mut c, &body, ASK_OP);
    let (Some(weight), Some(first), true) = (weight, about.first(), c.problems.is_empty()) else {
        return Err(c.problems);
    };
    let asked: Vec<Value> = qs.iter().map(Question::to_json).collect();
    Ok(Relayed {
        comment: json!({"op": "comment", "id": first, "body": body}),
        ask: Some(json!({"about": about, "weight": weight, "qs": asked})),
        said: None,
        // he is shown the whole text, however the comment holds it
        show: Some(ask_text(&qs, MAX_Q_CHARS, &mark)),
        about,
        record: None,
    })
}

/// Read one `relay_answer` op at `path`, or say everything wrong with it: one
/// comment for each answered question, in the order answered. `lookup` finds
/// the round `to` names. The item the comments go on is checked as any
/// comment's is, by the caller.
pub(crate) fn relay(
    who: &Principal,
    op: &Value,
    path: &str,
    lookup: impl Fn(u64) -> Option<Asked>,
) -> Result<Vec<Relayed>, Vec<Problem>> {
    if !relays(who) {
        return Err(not_for(path, RELAY_OP));
    }
    let form = who.role() == Role::FormAgent;
    let mut c = Check {
        path,
        problems: Vec::new(),
    };
    let empty = Map::new();
    let o = op.as_object().unwrap_or(&empty);
    let to = o.get("to");
    let keys: &[&str] = if to.is_some() {
        &["op", "to", "answers", "words", "said_at"]
    } else {
        &["op", "about", "weight", "qs", "answers", "words", "said_at"]
    };
    c.known("", o, keys);
    let mut weight = None;
    let mut answered = Vec::new();
    let (about, qs, round) = match to {
        Some(to) => {
            let Some((to, asked)) = to.as_str().and_then(|s| Some((s, lookup(comment_no(s)?)?)))
            else {
                c.bad(
                    "/to",
                    "to is the comment of a round that was asked, as cm-7",
                );
                return Err(c.problems);
            };
            let list = |k: &str| asked.entry[k].as_array().cloned().unwrap_or_default();
            let about: Vec<String> = list("about")
                .iter()
                .filter_map(|a| a.as_str().map(str::to_owned))
                .collect();
            let qs: Vec<Question> = list("qs").iter().filter_map(Question::from_json).collect();
            weight = asked.entry.get("weight").cloned();
            answered = asked.answered;
            (about, qs, Some(to.to_owned()))
        }
        None => {
            let about = o.get("about").and_then(Value::as_str).unwrap_or("");
            if about.is_empty() {
                c.bad("/about", "about is the id of the ticket the answer is on");
            }
            if o.contains_key("weight") {
                weight = c.weight(o.get("weight")).map(|w| json!(w));
            }
            (vec![about.to_owned()], c.questions(o.get("qs")), None)
        }
    };
    let answers = c.answers(o.get("answers"), &qs);
    let words = o.get("words").and_then(Value::as_str);
    // a form's answer has picks and no words; an agent always sends words
    let words = if form && words.is_none() {
        None
    } else {
        let words = words.unwrap_or("");
        let chars = words.chars().count();
        if !has_visible(words) {
            c.bad("/words", "words is what he said, in his own words");
        } else if chars > MAX_WORDS_CHARS {
            c.bad(
                "/words",
                format!(
                    "words is {chars} characters and the most is {MAX_WORDS_CHARS}: quote only the sentences of his answer that decide it, in his own words"
                ),
            );
        }
        Some(words)
    };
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
    let (Some(said_at), Some(item), true) = (said_at, about.first(), c.problems.is_empty()) else {
        return Err(c.problems);
    };
    // a question put to him only now and left open is kept with the first
    let open: Vec<&Question> = if round.is_none() {
        qs.iter()
            .filter(|q| !answers.iter().any(|(n, _)| *n == q.n))
            .collect()
    } else {
        Vec::new()
    };
    let mut out = Vec::new();
    for (k, answer) in answers.iter().enumerate() {
        let (n, choice) = answer;
        // every answer names a question: checked above
        let Some(q) = qs.iter().find(|q| q.n == *n) else {
            continue;
        };
        let mut shown = vec![(q, Some(choice.as_str()))];
        if k == 0 {
            shown.extend(open.iter().map(|q| (*q, None)));
        }
        let mark = cut_mark(item);
        let body = fit(|max| text(&shown, words, &said_at, max, &mark));
        too_long(&mut c, &body, RELAY_OP);
        let followed = (q.rec != "none").then(|| &q.rec == choice);
        let mut said = json!({"said_at": said_at,
            "label": if form { FORM_YES } else { RELAYED },
            "answers": [{"n": n, "choice": choice, "followed": followed}]});
        if let Some(words) = words {
            said["words"] = json!(words);
        }
        if let Some(to) = &round {
            said["to"] = json!(to);
        }
        let ask = round.is_none().then(|| {
            let qs: Vec<Value> = shown.iter().map(|(q, _)| q.to_json()).collect();
            let mut v = json!({"about": about, "qs": qs});
            if let Some(w) = &weight {
                v["weight"] = w.clone();
            }
            v
        });
        // one record per design-level question; the same answer relayed
        // again writes no second one
        let design = weight.as_ref().is_some_and(|w| w == "design");
        let record = (design && !answered.contains(answer)).then(|| {
            let asked_in = round.as_deref().unwrap_or("the answer's own comment");
            let from = format!(
                "relay_answer on {item}: question {n}, asked in {asked_in}, answered in the comment written with this record"
            );
            decision(q, choice, words, &said_at, &from)
        });
        out.push(Relayed {
            comment: json!({"op": "comment", "id": item, "body": body}),
            ask,
            said: Some(said),
            show: None,
            about: about.clone(),
            record,
        });
    }
    if !c.problems.is_empty() {
        return Err(c.problems);
    }
    Ok(out)
}

/// Put into the journal record `blob` what `comments` (item, body) say he
/// said. `relayed` holds what `relay_answer` and `ask_round` made of them,
/// each with its place in `comments`; any other comment of an agent is read for [`habit`].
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
                said.extend(r.said.as_ref().map(|s| at(i, s)));
                ask.extend(r.ask.as_ref().map(|a| at(i, a)));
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
        let refused = relay(&Principal::connector("c", "s"), &op, "/ops/0", |_| None).unwrap_err();
        assert_eq!(refused[0].code, "not_permitted");
    }

    #[test]
    fn only_a_signed_in_person_may_label() {
        let v = View::default();
        let op = json!({"op": CONFIRM_OP, "to": "cm-1"});
        for who in [
            Principal::mcp("a", "s"),
            Principal::web("a", "s"),
            Principal::human("p", "s"),
            Principal::cli("a", "s").as_owner(),
            Principal::connector("c", "s"),
        ] {
            let e = label_op(&who, &v, &op, "/ops/0").unwrap_err();
            assert_eq!(e.code, "not_permitted", "{who:?}");
        }
        // the person gets as far as the comment, which is not there
        let e = label_op(&Principal::web_human("p", "s"), &v, &op, "/ops/0").unwrap_err();
        assert_eq!(e.code, "invalid_argument");
    }
}
