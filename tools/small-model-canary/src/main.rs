//! `small-model-canary pack --out DIR` and
//! `small-model-canary score --answers DIR --model ID --out FILE [--summary FILE]`.
//!
//! `pack` writes `context.txt`, `questions.json` and `requests.jsonl` (one
//! `{"id", "body"}` chat request per line). The workflow posts each body to
//! a local llama.cpp server and saves the raw response as `ANSWERS/<id>.json`.
//! `score` reads those, judges every answer with the deterministic checks in
//! the library and writes the result JSON. It exits 0 whether the model did
//! well or badly (the workflow reads the result); exit 2 is bad usage or a
//! broken pack.

#![forbid(unsafe_code)]

use serde_json::{Value, json};
use small_model_canary::{
    SAMPLE_BRIEF, Scored, answer_text, catalog_tools, context, pack_hash, questions, request_body,
    result_json, score_answer, summary_md,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("::error::small-model-canary: {msg}");
            ExitCode::from(2)
        }
    }
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn need(args: &[String], name: &str) -> Result<String, String> {
    flag(args, name).ok_or_else(|| format!("{name} is required"))
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    fs::write(path, text).map_err(|e| format!("write {}: {e}", path.display()))
}

fn run(args: Vec<String>) -> Result<(), String> {
    let brief: Value =
        serde_json::from_str(SAMPLE_BRIEF).map_err(|e| format!("sample brief: {e}"))?;
    let tools = catalog_tools();
    let qs = questions(&tools, &brief)?;
    let ctx = context(&tools, &brief);
    match args.first().map(String::as_str) {
        Some("pack") => {
            let out = PathBuf::from(need(&args, "--out")?);
            fs::create_dir_all(&out).map_err(|e| format!("create {}: {e}", out.display()))?;
            write(&out.join("context.txt"), &ctx)?;
            let qjson: Vec<Value> = qs
                .iter()
                .map(|q| json!({"id": q.id, "ask": q.ask, "expected": q.expected}))
                .collect();
            write(
                &out.join("questions.json"),
                &serde_json::to_string_pretty(&json!({"pack_hash": pack_hash(&ctx, &qs), "questions": qjson}))
                    .map_err(|e| e.to_string())?,
            )?;
            let lines: Vec<String> = qs
                .iter()
                .map(|q| json!({"id": q.id, "body": request_body(&ctx, q)}).to_string())
                .collect();
            write(&out.join("requests.jsonl"), &(lines.join("\n") + "\n"))?;
            println!(
                "pack: {} questions, {} bytes of context, hash {}",
                qs.len(),
                ctx.len(),
                pack_hash(&ctx, &qs)
            );
            Ok(())
        }
        Some("score") => {
            let answers = PathBuf::from(need(&args, "--answers")?);
            let model = need(&args, "--model")?;
            let out = PathBuf::from(need(&args, "--out")?);
            let mut scored = Vec::new();
            for q in &qs {
                // A missing or unreadable response is an empty answer: a fail.
                let raw = fs::read_to_string(answers.join(format!("{}.json", q.id)))
                    .unwrap_or_default();
                let answer = answer_text(&raw);
                scored.push(Scored {
                    id: q.id,
                    expected: q.expected.clone(),
                    how: score_answer(q, &answer),
                    answer,
                });
            }
            let result = result_json(&model, &pack_hash(&ctx, &qs), &scored);
            write(
                &out,
                &serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?,
            )?;
            let summary = summary_md(&result);
            if let Some(p) = flag(&args, "--summary") {
                write(Path::new(&p), &summary)?;
            }
            print!("{summary}");
            Ok(())
        }
        _ => Err("usage: small-model-canary pack --out DIR | score --answers DIR --model ID --out FILE [--summary FILE]".into()),
    }
}
