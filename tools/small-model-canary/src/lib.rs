//! The small-model canary (FT-194, design R11).
//!
//! A small model reads the MCP tool descriptions and a sample brief and
//! answers a fixed set of questions. If small models start failing it, the
//! MCP surface got too complicated. The canary never blocks anything.
//!
//! Three deterministic parts, no model inside them:
//!
//! * [`context`]: the input pack, the tool descriptions from
//!   `flynnos_mcp::tools::catalog()` and the synthetic `fixtures/sample-brief.json`;
//! * [`questions`]: the fixed questions, each with one exact expected answer
//!   (a tool name, an id or yes/no). The expected answers are read from the
//!   fixture or checked against the catalog, so the pack and the answers
//!   cannot drift apart;
//! * [`score_answer`]: a model's text counts only if it passes these checks:
//!   its first line is exactly the expected answer, or it names exactly one
//!   of the question's candidate answers and that one is the expected one.
//!
//! Synthetic data only. Small bots get flat task cards (`view=card`), never MCP;
//! this canary reads the tool text and the brief as plain text on purpose.

#![forbid(unsafe_code)]

use serde_json::{Value, json};

/// The synthetic sample brief (a trimmed brief/2 shape).
pub const SAMPLE_BRIEF: &str = include_str!("../fixtures/sample-brief.json");

/// The result file's schema name.
pub const RESULT_SCHEMA: &str = "small-model-canary/1";

/// Fraction of correct answers below which the canary raises a finding.
pub const THRESHOLD: f64 = 0.7;

/// The system prompt: short, so the context carries the weight.
pub const SYSTEM: &str = "You answer questions about a list of tools and a sample brief. \
Reply with only the answer: one tool name, one id, or yes or no. No explanation.";

/// One tool: name and description (the text a client shows its model).
pub type Tool = (String, String);

/// The tools as the server lists them today.
pub fn catalog_tools() -> Vec<Tool> {
    flynnos_mcp::tools::catalog()
        .into_iter()
        .map(|t| (t.name.to_string(), t.description))
        .collect()
}

/// One fixed question and its exact answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub id: &'static str,
    pub ask: String,
    pub expected: String,
    /// Every answer the question could sensibly have, for the lenient check.
    pub candidates: Vec<String>,
}

/// The pack text a model reads: tool descriptions, then the sample brief
/// as compact JSON.
pub fn context(tools: &[Tool], brief: &Value) -> String {
    let mut out = String::from("## Tools\n");
    for (name, desc) in tools {
        out.push_str(&format!("- {name}: {desc}\n"));
    }
    out.push_str("\n## Sample brief (JSON)\n");
    out.push_str(&brief.to_string());
    out.push('\n');
    out
}

fn text<'a>(brief: &'a Value, ptr: &str) -> Result<&'a str, String> {
    brief
        .pointer(ptr)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("sample brief has no text at {ptr}"))
}

fn ids(brief: &Value, key: &str) -> Vec<String> {
    brief[key]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|r| r["id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The fixed question set. Tool answers must be real tools in `tools`;
/// brief answers are read from `brief`.
pub fn questions(tools: &[Tool], brief: &Value) -> Result<Vec<Question>, String> {
    let names: Vec<String> = tools.iter().map(|t| t.0.clone()).collect();
    let tool_q = |id: &'static str, ask: &str, expected: &str| -> Result<Question, String> {
        if !names.iter().any(|n| n == expected) {
            return Err(format!("question {id}: no tool named {expected}"));
        }
        Ok(Question {
            id,
            ask: ask.to_string(),
            expected: expected.to_string(),
            candidates: names.clone(),
        })
    };
    // Every id the brief lists in a row, so a wrong id is also a candidate.
    let mut brief_ids: Vec<String> = Vec::new();
    for key in [
        "needs_flynn",
        "blocked",
        "in_progress",
        "next",
        "retractions",
    ] {
        brief_ids.extend(ids(brief, key));
    }
    let id_q = |id: &'static str, ask: &str, expected: &str| Question {
        id,
        ask: ask.to_string(),
        expected: expected.to_string(),
        candidates: brief_ids.clone(),
    };
    let first = |key: &str| -> Result<String, String> {
        ids(brief, key)
            .into_iter()
            .next()
            .ok_or_else(|| format!("sample brief has no row in {key}"))
    };
    let safe = text(brief, "/card/safe")?;
    if safe != "yes" && safe != "no" {
        return Err(format!("sample brief card.safe is {safe:?}, not yes or no"));
    }
    let session = text(brief, "/card/session")?;
    Ok(vec![
        tool_q("tool-start", "Which tool starts a session?", "brief")?,
        tool_q(
            "tool-preview",
            "Which tool previews changes as a dry run and writes nothing?",
            "plan",
        )?,
        tool_q("tool-commit", "Which tool commits a plan_id?", "apply")?,
        tool_q(
            "tool-note",
            "Which tool appends a note to an item without locking it?",
            "comment",
        )?,
        tool_q(
            "tool-lease",
            "Which tool locks items with a lease so others cannot change them?",
            "claim",
        )?,
        id_q(
            "brief-waiting",
            "In the sample brief, which item is waiting on Flynn? Answer with its id.",
            &first("needs_flynn")?,
        ),
        id_q(
            "brief-blocked",
            "In the sample brief, which item is blocked? Answer with its id.",
            &first("blocked")?,
        ),
        id_q(
            "brief-next",
            "In the sample brief, which item is listed first under next? Answer with its id.",
            &first("next")?,
        ),
        Question {
            id: "brief-safe",
            ask: "In the sample brief, is it safe to act? Answer yes or no.".into(),
            expected: safe.to_string(),
            candidates: vec!["yes".into(), "no".into()],
        },
        Question {
            id: "brief-session",
            ask: "In the sample brief, what is the session id?".into(),
            expected: session.to_string(),
            // a decoy, so an answer naming two session ids is not "lenient"
            candidates: vec![session.to_string(), "s-0-0000".into()],
        },
    ])
}

/// The chat request for one question. Every question shares the same
/// system prompt and context, so the server can reuse its prompt cache.
pub fn request_body(context: &str, q: &Question) -> Value {
    json!({
        "model": "canary",
        "messages": [
            {"role": "system", "content": SYSTEM},
            {"role": "user", "content": format!("{context}\nQuestion: {}\nAnswer:", q.ask)}
        ],
        "temperature": 0,
        "seed": 1,
        "max_tokens": 16,
        "cache_prompt": true,
        "chat_template_kwargs": {"enable_thinking": false}
    })
}

/// The pack's fingerprint (sha256, hex) over the context and the questions:
/// scores compare across runs only when it matches.
pub fn pack_hash(context: &str, qs: &[Question]) -> String {
    let mut all = context.as_bytes().to_vec();
    for q in qs {
        all.extend_from_slice(format!("\n{}|{}|{}", q.id, q.ask, q.expected).as_bytes());
    }
    disc_sha256::sha256(&all)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// How an answer was judged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// The first line is exactly the expected answer.
    Exact,
    /// The text names exactly one candidate and it is the expected one.
    Lenient,
    /// Wrong, empty, or naming more than one candidate.
    Fail,
}

impl How {
    pub fn name(self) -> &'static str {
        match self {
            How::Exact => "exact",
            How::Lenient => "lenient",
            How::Fail => "fail",
        }
    }
    pub fn ok(self) -> bool {
        self != How::Fail
    }
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':')
}

/// Judge one model answer. Deterministic: no model, no network.
pub fn score_answer(q: &Question, answer: &str) -> How {
    let first = answer
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let first = first.trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | '.' | '*' | ' '));
    if !first.is_empty() && first.eq_ignore_ascii_case(&q.expected) {
        return How::Exact;
    }
    let tokens: Vec<&str> = answer
        .split(|c: char| !is_token_char(c))
        .filter(|t| !t.is_empty())
        .collect();
    let mut named: Vec<&str> = Vec::new();
    for c in &q.candidates {
        if tokens.iter().any(|t| t.eq_ignore_ascii_case(c)) && !named.contains(&c.as_str()) {
            named.push(c);
        }
    }
    if named.len() == 1 && named[0].eq_ignore_ascii_case(&q.expected) {
        How::Lenient
    } else {
        How::Fail
    }
}

/// The text of a chat-completions response, or "" when it has none.
pub fn answer_text(response: &str) -> String {
    serde_json::from_str::<Value>(response)
        .ok()
        .and_then(|v| {
            v.pointer("/choices/0/message/content")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default()
}

/// One scored question for the result file.
pub struct Scored {
    pub id: &'static str,
    pub expected: String,
    pub answer: String,
    pub how: How,
}

/// The result JSON.
pub fn result_json(model: &str, pack_hash: &str, scored: &[Scored]) -> Value {
    let correct = scored.iter().filter(|s| s.how.ok()).count();
    let total = scored.len();
    let score = if total == 0 {
        0.0
    } else {
        correct as f64 / total as f64
    };
    json!({
        "schema": RESULT_SCHEMA,
        "model": model,
        "pack_hash": pack_hash,
        "total": total,
        "correct": correct,
        "score": score,
        "threshold": THRESHOLD,
        "below_threshold": score < THRESHOLD,
        "results": scored.iter().map(|s| json!({
            "id": s.id,
            "expected": s.expected,
            // outside text: kept short, one line
            "answer": s.answer.lines().next().unwrap_or("").chars().take(80).collect::<String>(),
            "how": s.how.name(),
            "ok": s.how.ok(),
        })).collect::<Vec<_>>(),
    })
}

/// The job summary, markdown.
pub fn summary_md(result: &Value) -> String {
    let mut out = format!(
        "### Small-model canary\n\nModel `{}`: **{}/{}** correct (threshold {:.0}%).\n\n| question | expected | answer | judged |\n|---|---|---|---|\n",
        result["model"].as_str().unwrap_or("?"),
        result["correct"],
        result["total"],
        result["threshold"].as_f64().unwrap_or(0.0) * 100.0,
    );
    for r in result["results"].as_array().into_iter().flatten() {
        let cell = |k: &str| r[k].as_str().unwrap_or("").replace('|', "/");
        out.push_str(&format!(
            "| {} | `{}` | `{}` | {} |\n",
            cell("id"),
            cell("expected"),
            cell("answer"),
            cell("how")
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack() -> (Vec<Tool>, Value) {
        (
            catalog_tools(),
            serde_json::from_str(SAMPLE_BRIEF).expect("fixture is JSON"),
        )
    }

    fn q<'a>(qs: &'a [Question], id: &str) -> &'a Question {
        qs.iter().find(|q| q.id == id).expect("question")
    }

    #[test]
    fn expected_answers_are_pinned() {
        let (tools, brief) = pack();
        let qs = questions(&tools, &brief).expect("questions");
        let got: Vec<(&str, &str)> = qs.iter().map(|q| (q.id, q.expected.as_str())).collect();
        assert_eq!(
            got,
            vec![
                ("tool-start", "brief"),
                ("tool-preview", "plan"),
                ("tool-commit", "apply"),
                ("tool-note", "comment"),
                ("tool-lease", "claim"),
                ("brief-waiting", "FT-31"),
                ("brief-blocked", "FT-23"),
                ("brief-next", "FT-41"),
                ("brief-safe", "no"),
                ("brief-session", "s-4-9f3a"),
            ]
        );
    }

    #[test]
    fn a_missing_tool_is_an_error_not_a_silent_pass() {
        let (_, brief) = pack();
        let err = questions(&[("find".into(), "x".into())], &brief).unwrap_err();
        assert!(err.contains("no tool named brief"), "{err}");
    }

    #[test]
    fn the_pack_is_deterministic_and_carries_the_answers() {
        let (tools, brief) = pack();
        let (a, b) = (context(&tools, &brief), context(&tools, &brief));
        assert_eq!(a, b);
        assert!(a.contains("- brief: Start here"));
        assert!(a.contains("s-4-9f3a"));
        let qs = questions(&tools, &brief).expect("questions");
        assert_eq!(pack_hash(&a, &qs), pack_hash(&b, &qs));
        assert_eq!(pack_hash(&a, &qs).len(), 64);
    }

    #[test]
    fn scoring_is_exact_lenient_or_fail() {
        let (tools, brief) = pack();
        let qs = questions(&tools, &brief).expect("questions");
        let start = q(&qs, "tool-start");
        assert_eq!(score_answer(start, "brief"), How::Exact);
        assert_eq!(score_answer(start, "  `Brief`.\n"), How::Exact);
        assert_eq!(score_answer(start, "The tool is brief."), How::Lenient);
        assert_eq!(score_answer(start, "find"), How::Fail);
        assert_eq!(score_answer(start, "brief or find"), How::Fail);
        assert_eq!(score_answer(start, ""), How::Fail);
        let safe = q(&qs, "brief-safe");
        assert_eq!(score_answer(safe, "No"), How::Exact);
        assert_eq!(score_answer(safe, "No, it is not safe."), How::Lenient);
        assert_eq!(score_answer(safe, "yes"), How::Fail);
        let waiting = q(&qs, "brief-waiting");
        assert_eq!(score_answer(waiting, "FT-31"), How::Exact);
        assert_eq!(score_answer(waiting, "FT-23"), How::Fail);
        assert_eq!(score_answer(waiting, "FT-31 and FT-23"), How::Fail);
        let session = q(&qs, "brief-session");
        assert_eq!(score_answer(session, "s-4-9f3a"), How::Exact);
        assert_eq!(score_answer(session, "s-4-0000"), How::Fail);
    }

    #[test]
    fn answers_come_out_of_chat_responses() {
        let r = r#"{"choices":[{"message":{"content":"plan"}}]}"#;
        assert_eq!(answer_text(r), "plan");
        assert_eq!(answer_text("not json"), "");
        assert_eq!(answer_text(r#"{"choices":[]}"#), "");
    }

    #[test]
    fn the_result_counts_and_flags_the_threshold() {
        let scored = |ok: bool| Scored {
            id: "x",
            expected: "a".into(),
            answer: "a".into(),
            how: if ok { How::Exact } else { How::Fail },
        };
        let mut all: Vec<Scored> = (0..10).map(|i| scored(i < 7)).collect();
        let r = result_json("m", "h", &all);
        assert_eq!(r["correct"], 7);
        assert_eq!(r["below_threshold"], false);
        all[0] = scored(false);
        let r = result_json("m", "h", &all);
        assert_eq!(r["correct"], 6);
        assert_eq!(r["below_threshold"], true);
        assert!(summary_md(&r).contains("**6/10**"));
    }

    #[test]
    fn requests_share_one_prefix() {
        let (tools, brief) = pack();
        let ctx = context(&tools, &brief);
        let qs = questions(&tools, &brief).expect("questions");
        let a = request_body(&ctx, &qs[0]);
        let b = request_body(&ctx, &qs[1]);
        assert_eq!(a["messages"][0], b["messages"][0]);
        assert_eq!(a["temperature"], 0);
        let (ua, ub) = (
            a["messages"][1]["content"].as_str().unwrap(),
            b["messages"][1]["content"].as_str().unwrap(),
        );
        assert!(ua.starts_with(&ctx) && ub.starts_with(&ctx));
    }
}
