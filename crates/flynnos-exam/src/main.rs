//! `flynnos-exam run --config FILE [--dry-run]`: the cold-start exam.
//!
//! The config (JSON, on the Mac, never in a repo) says:
//!
//! ```json
//! {"examiner": ["/usr/bin/ssh", "-T", "...", "flynnos@arcade.local"],
//!  "examinee": "runner",
//!  "claude": ["claude"],
//!  "mcp_config": "/path/to/runner-mcp.json",
//!  "wake": "/path/to/wake-1.md",
//!  "model": "claude-sonnet-5-5",
//!  "record": {"asset": "AS-1", "meter": "orient_exam"}}
//! ```
//!
//! `examiner` is the door the questions are read through; `mcp_config` gives
//! the examinee its own door (the runner key) and nothing else. `model` and
//! `record` are optional. `--dry-run` prints the questions and the expected
//! answers and runs no model.

use flynnos_copy::door::{Door, LineRpc};
use flynnos_exam::{Reading, claude_result_text, parse_answers, prompt, questions, report, score};
use serde_json::{Value, json};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const USAGE: &str = "usage: flynnos-exam run --config FILE [--dry-run]";
const DOOR_TIMEOUT: Duration = Duration::from_secs(60);
/// The FlynnOS read tools the examinee may use.
const TOOLS: &[&str] = &[
    "mcp__flynnos__brief",
    "mcp__flynnos__find",
    "mcp__flynnos__get",
];

fn die(msg: &str) -> ! {
    eprintln!("flynnos-exam: {msg}");
    std::process::exit(2);
}

fn strings(v: &Value, key: &str) -> Vec<String> {
    v[key]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn read_state(door: &mut LineRpc) -> Reading {
    let brief = door
        .call("brief", json!({"budget": 6000}))
        .map(|r| r.body)
        .unwrap_or_else(|e| die(&format!("examiner brief: {e}")));
    let newest_decision = door
        .call(
            "find",
            json!({"queries": [{"kinds": ["decision"], "order": "-id", "limit": 1}]}),
        )
        .ok()
        .and_then(|r| {
            r.body["results"][0]["rows"][0]["id"]
                .as_str()
                .map(str::to_string)
        });
    Reading {
        brief,
        newest_decision,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some("run") {
        die(USAGE);
    }
    let mut config = None;
    let mut dry = false;
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--config" => config = it.next().cloned(),
            "--dry-run" => dry = true,
            _ => die(USAGE),
        }
    }
    let path = config.unwrap_or_else(|| die(USAGE));
    let cfg: Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| die(&format!("{path}: not a readable JSON config")));
    let examiner = strings(&cfg, "examiner");
    let examinee = cfg["examinee"]
        .as_str()
        .unwrap_or_else(|| die("config: examinee (the examinee's agent name) is required"))
        .to_string();
    if examiner.is_empty() {
        die("config: examiner (the examiner's door command) is required");
    }

    let mut door = LineRpc::spawn(&examiner, DOOR_TIMEOUT)
        .unwrap_or_else(|e| die(&format!("examiner door: {e}")));
    let before = read_state(&mut door);
    let session = before.brief["session"].as_str().map(str::to_string);
    if dry {
        for q in questions(&[before], &examinee) {
            println!("{}: {}  -> {:?}", q.key, q.text, q.expect);
        }
        return;
    }

    let claude = {
        let c = strings(&cfg, "claude");
        if c.is_empty() {
            vec!["claude".to_string()]
        } else {
            c
        }
    };
    let mcp = cfg["mcp_config"]
        .as_str()
        .unwrap_or_else(|| die("config: mcp_config is required"));
    let wake = cfg["wake"]
        .as_str()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_else(|| die("config: wake (the wake text file) is required and readable"));
    // The questions are the same for every reading; the prompt names no
    // answers, so it can be written before the run.
    let text = prompt(&questions(std::slice::from_ref(&before), &examinee));
    // A fresh, empty working directory: no project CLAUDE.md, no repo.
    let dir = std::env::temp_dir().join(format!("flynnos-exam-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| die(&format!("temp dir: {e}")));
    let mut cmd = Command::new(&claude[0]);
    cmd.args(&claude[1..])
        .current_dir(&dir)
        .args(["-p", &text, "--output-format", "json"])
        .args(["--mcp-config", mcp, "--strict-mcp-config"])
        .arg("--allowedTools")
        .args(TOOLS)
        .args(["--append-system-prompt", &wake]);
    if let Some(m) = cfg["model"].as_str() {
        cmd.args(["--model", m]);
    }
    let out = cmd
        .output()
        .unwrap_or_else(|e| die(&format!("cannot start {}: {e}", claude[0])));
    let _ = std::fs::remove_dir_all(&dir);
    let reply = claude_result_text(&String::from_utf8_lossy(&out.stdout));

    let after = read_state(&mut door);
    let qs = questions(&[before, after], &examinee);
    let answers = parse_answers(&reply);
    let (n, marks) = score(&qs, answers.as_ref());
    let r = report(n, &marks);
    println!("{r}");

    if let Some(rec) = cfg.get("record").filter(|v| v.is_object()) {
        let (Some(asset), Some(meter)) = (rec["asset"].as_str(), rec["meter"].as_str()) else {
            die("config: record needs asset and meter");
        };
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let mut call = json!({
            "ops": [{"op": "record_meter", "asset": asset, "meter": meter, "value": n}],
            "idempotency_key": format!("k-exam-{ms}"),
        });
        if let Some(s) = session {
            call["session"] = json!(s);
        }
        match door.call("apply", call) {
            Ok(rep) if !rep.is_error => {
                eprintln!("flynnos-exam: recorded {n}/5 on {asset} {meter}")
            }
            Ok(rep) => eprintln!("flynnos-exam: not recorded: {}", rep.body),
            Err(e) => eprintln!("flynnos-exam: not recorded: {e}"),
        }
    }
}
