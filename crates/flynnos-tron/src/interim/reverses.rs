//! `reverses` on a `comment` op (FT-1913, lane 8D): the comment or receipt
//! this write takes back. A receipt key, set by the session: no record
//! changes. A call without it is exactly what it was.

use crate::Tron;
use flynnos_items::plan::Refused;
use flynnos_items::schema::Problem;
use serde_json::Value;

/// The receipt key.
pub(super) const KEY: &str = "reverses";

/// What the ops of a request name, once [`Tron::reverses`] has let them by.
pub(super) fn named(ops: &Value) -> Option<&str> {
    ops.as_array()?
        .iter()
        .filter(|o| o["op"] == "comment")
        .find_map(|o| o.get(KEY)?.as_str())
}

/// `cm-7` or `rc-7`, and nothing near it.
fn parse(s: &str) -> Option<(&str, u64)> {
    let (kind, n) = s.split_once('-')?;
    let digits = !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit());
    matches!(kind, "cm" | "rc")
        .then(|| n.parse::<u64>().ok().filter(|_| digits))
        .flatten()
        .map(|n| (kind, n))
}

impl<S: disc::Store> Tron<S>
where
    S::Error: std::fmt::Debug,
{
    /// The one comment or receipt the request's comments take back. One write
    /// has one receipt, so one value: a second one is refused, never dropped.
    pub(super) fn reverses(&self, ops: &Value) -> Result<Option<String>, Refused> {
        let mut one: Option<String> = None;
        let mut problems = Vec::new();
        for (i, o) in ops.as_array().into_iter().flatten().enumerate() {
            let bad = |at: &str, code: &'static str, msg: String| {
                Problem::new(format!("/ops/{i}{at}"), code, msg)
            };
            if o["op"] == "for_each"
                && o["template"]["op"] == "comment"
                && o["template"].get(KEY).is_some()
            {
                problems.push(bad(
                    "/template/reverses",
                    "invalid_argument",
                    "reverses goes on one comment op, not on a for_each template".into(),
                ));
            }
            let Some(v) = o.get(KEY).filter(|_| o["op"] == "comment") else {
                continue;
            };
            let Some((s, (kind, n))) = v.as_str().and_then(|s| Some((s, parse(s)?))) else {
                problems.push(bad(
                    "/reverses",
                    "invalid_argument",
                    "reverses names a comment (cm-7) or a receipt (rc-7)".into(),
                ));
                continue;
            };
            let there = self.reader.read(|v, _| match kind {
                "cm" => v.comments.values().flatten().any(|c| c.no == n),
                _ => v.journal.contains_key(&n),
            });
            if !there {
                problems.push(bad("/reverses", "not_found", format!("no {s} to reverse")));
            } else if one.as_deref().is_some_and(|first| first != s) {
                problems.push(bad(
                    "/reverses",
                    "invalid_argument",
                    "one call reverses one comment or receipt: send the second in its own call"
                        .into(),
                ));
            } else {
                one = Some(s.to_owned());
            }
        }
        if problems.is_empty() {
            Ok(one)
        } else {
            Err(Refused {
                problems,
                ..Default::default()
            })
        }
    }
}
