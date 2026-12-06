//! Dev tool (not run in CI): the token budget of the tool surface.
//!
//! ```text
//! tool-budget check      # offline: the same checks CI makes
//! tool-budget estimate   # rewrite tool-tokens.json with chars/2.19 estimates
//!                        # (refuses to replace real counts without --force)
//! tool-budget chars      # rendered characters per tool (to recalibrate)
//! tool-budget refresh    # rewrite it with Anthropic count_tokens numbers
//! ```
//!
//! `refresh` reads ANTHROPIC_API_KEY from the environment (never from a
//! file, never printed, never on a command line) and calls
//! https://api.anthropic.com/v1/messages/count_tokens through `curl`, which
//! gets the key on stdin. Each tool is counted as Claude sees it (name,
//! description, input_schema) minus a one-tool filler baseline, so the
//! per-request tool overhead is not charged to any tool. The model is
//! FLYNNOS_COUNT_MODEL, default claude-sonnet-5-5.

use flynnos_mcp::budget::{self, Snapshot};
use flynnos_mcp::{server_instructions, tools};
use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

/// The key goes into a curl config line: refuse anything that could break
/// out of it, before any process is started.
fn check_key(key: &str) -> Result<(), String> {
    let ok = !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        Err("ANTHROPIC_API_KEY has characters outside A-Z a-z 0-9 _ - (not printed)".into())
    }
}

fn count(key: &str, model: &str, system: Option<&str>, tools: &[Value]) -> Result<u64, String> {
    check_key(key)?;
    let mut body = json!({"model": model, "messages": [{"role": "user", "content": "x"}]});
    if let Some(s) = system {
        body["system"] = json!(s);
    }
    if !tools.is_empty() {
        body["tools"] = json!(tools);
    }
    // curl reads its config (with the key header) from stdin: the key is not
    // visible in the process list.
    let mut child = Command::new("curl")
        .args([
            "-q",
            "-sS",
            "--fail-with-body",
            "-K",
            "-",
            "-X",
            "POST",
            "https://api.anthropic.com/v1/messages/count_tokens",
            "-H",
            "anthropic-version: 2023-06-01",
            "-H",
            "content-type: application/json",
            "--data-binary",
            &body.to_string(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run curl: {e}"))?;
    let cfg = format!("header = \"x-api-key: {key}\"\n");
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(cfg.as_bytes())
        .map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        return Err(format!(
            "count_tokens failed: {} {}",
            text.trim(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("bad reply: {e}"))?;
    v["input_tokens"]
        .as_u64()
        .ok_or_else(|| format!("no input_tokens in reply: {}", text.trim()))
}

fn refresh() -> Result<Snapshot, String> {
    let key = std::env::var("ANTHROPIC_API_KEY")
        .map_err(|_| "ANTHROPIC_API_KEY is not set in the environment".to_owned())?;
    check_key(&key)?;
    let model = std::env::var("FLYNNOS_COUNT_MODEL").unwrap_or_else(|_| "claude-sonnet-5-5".into());
    let catalog = tools::catalog();
    let instr = server_instructions();
    let filler = json!({"name": "x", "description": "x", "input_schema": {"type": "object"}});
    let base = count(&key, &model, None, std::slice::from_ref(&filler))?;
    let mut out = Vec::new();
    for d in &catalog {
        let n = count(
            &key,
            &model,
            None,
            &[filler.clone(), budget::render_tool(d)],
        )?;
        out.push((d.name.to_owned(), n.saturating_sub(base)));
        eprintln!("{}: {} tokens", d.name, n.saturating_sub(base));
    }
    let i = count(&key, &model, Some(&instr), &[])?.saturating_sub(count(
        &key,
        &model,
        Some("x"),
        &[],
    )?);
    Ok(Snapshot {
        estimated: false,
        method: format!(
            "count_tokens, model {model}; each tool minus a one-tool filler baseline; instructions minus a one-character system prompt"
        ),
        hash: budget::surface_hash(&catalog, &instr),
        instructions_tokens: i,
        tools: out,
    })
}

fn main() {
    let cmd = std::env::args().nth(1).unwrap_or_default();
    let catalog = tools::catalog();
    let instr = server_instructions();
    let snap = match cmd.as_str() {
        "check" => {
            let text = std::fs::read_to_string(budget::snapshot_path()).unwrap_or_default();
            let snap = Snapshot::parse(&text).unwrap_or_else(|e| {
                eprintln!("tool-tokens.json: {e}");
                std::process::exit(1)
            });
            let r = budget::check(&catalog, &instr, &snap);
            for w in &r.warnings {
                println!("warning: {w}");
            }
            for e in &r.errors {
                println!("error: {e}");
            }
            println!(
                "always-loaded {} tokens, catalogue {} tokens",
                r.always_loaded, r.catalogue
            );
            std::process::exit(i32::from(!r.errors.is_empty()));
        }
        "estimate" => {
            let force = std::env::args().any(|a| a == "--force");
            let old = std::fs::read_to_string(budget::snapshot_path())
                .ok()
                .and_then(|t| Snapshot::parse(&t).ok());
            if old.is_some_and(|o| !o.estimated) && !force {
                eprintln!(
                    "tool-budget: tool-tokens.json holds real count_tokens numbers; `estimate` would replace them with estimates. Pass --force to do it anyway."
                );
                std::process::exit(1);
            }
            Snapshot::estimate(&catalog, &instr)
        }
        "chars" => {
            // for recalibrating CHARS_PER_TOKEN: rendered characters per tool
            for d in &catalog {
                println!(
                    "{} {} (description {}, schema {})",
                    d.name,
                    budget::render_tool_text(d).chars().count(),
                    d.description.chars().count(),
                    budget::canon(&d.schema).chars().count()
                );
            }
            return;
        }
        "refresh" => refresh().unwrap_or_else(|e| {
            eprintln!("tool-budget: {e}");
            std::process::exit(1)
        }),
        _ => {
            eprintln!("usage: tool-budget check|estimate|chars|refresh");
            std::process::exit(2);
        }
    };
    std::fs::write(budget::snapshot_path(), snap.to_json()).unwrap_or_else(|e| {
        eprintln!("cannot write snapshot: {e}");
        std::process::exit(1)
    });
    eprintln!("wrote {}", budget::snapshot_path().display());
}
