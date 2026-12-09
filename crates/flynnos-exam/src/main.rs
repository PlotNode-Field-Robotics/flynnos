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
use flynnos_exam::{
    KEYS, Reading, check_reading, claude_ok, parse_answers, prompt, questions, report, score,
};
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

/// What the examiner reads; any failure is an error, never a silent "none".
fn read_state(door: &mut LineRpc) -> Result<Reading, String> {
    let brief = door
        .call("brief", json!({}))
        .map_err(|e| format!("brief: {e}"))?;
    if brief.is_error {
        return Err(format!("brief refused: {}", brief.body));
    }
    let found = door
        .call(
            "find",
            json!({"queries": [{"kinds": ["decision"], "order": "-id", "limit": 1}]}),
        )
        .map_err(|e| format!("find: {e}"))?;
    let rows = &found.body["results"][0]["rows"];
    if found.is_error || !rows.is_array() {
        return Err(format!("find decisions refused: {}", found.body));
    }
    let r = Reading {
        brief: brief.body,
        newest_decision: rows[0]["id"].as_str().map(str::to_string),
    };
    check_reading(&r)?;
    Ok(r)
}

/// Run `cmd` with a deadline; `None` when it ran over (it is killed).
fn run_with_deadline(cmd: &mut Command, limit: Duration) -> Option<std::process::Output> {
    use std::io::Read;
    let mut child = cmd
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit())
        .stdin(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = stdout.read_to_end(&mut v);
        v
    });
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout = reader.join().unwrap_or_default();
                return Some(std::process::Output {
                    status,
                    stdout,
                    stderr: Vec::new(),
                });
            }
            Ok(None) if start.elapsed() < limit => {
                std::thread::sleep(Duration::from_millis(200));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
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
    let before = read_state(&mut door).unwrap_or_else(|e| die(&format!("examiner: {e}")));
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
    // A fresh, empty working directory: no project CLAUDE.md, no repo. No
    // built-in tools, no user or local settings (hooks, plugins): only the
    // examinee's own FlynnOS door and its three read tools. (The user-level
    // CLAUDE.md, which carries the same wake block, may still load.)
    let dir = std::env::temp_dir().join(format!("flynnos-exam-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| die(&format!("temp dir: {e}")));
    let mut cmd = Command::new(&claude[0]);
    cmd.args(&claude[1..])
        .current_dir(&dir)
        .args(["-p", &text, "--output-format", "json"])
        .args(["--mcp-config", mcp, "--strict-mcp-config"])
        .args(["--tools", ""])
        .args(["--setting-sources", "project"])
        .arg("--allowedTools")
        .args(TOOLS)
        .args(["--append-system-prompt", &wake]);
    if let Some(m) = cfg["model"].as_str() {
        cmd.args(["--model", m]);
    }
    let limit = Duration::from_secs(cfg["timeout_s"].as_u64().unwrap_or(600));
    let out = run_with_deadline(&mut cmd, limit);
    let _ = std::fs::remove_dir_all(&dir);
    let Some(out) = out else {
        die(&format!(
            "claude did not finish in {} s (or could not start); nothing scored or recorded",
            limit.as_secs()
        ));
    };
    let reply = claude_ok(out.status.success(), &String::from_utf8_lossy(&out.stdout))
        .unwrap_or_else(|e| die(&format!("{e}; nothing scored or recorded")));

    // the door may have gone stale during the run: one fresh connection
    let after = read_state(&mut door).or_else(|_| {
        LineRpc::spawn(&examiner, DOOR_TIMEOUT)
            .map_err(|e| e.to_string())
            .and_then(|mut d| {
                let r = read_state(&mut d);
                door = d;
                r
            })
    });
    let mut readings = vec![before];
    match after {
        Ok(a) => readings.push(a),
        Err(e) => eprintln!("flynnos-exam: second reading failed ({e}); marking from the first"),
    }
    let qs = questions(&readings, &examinee);
    let answers = parse_answers(&reply, KEYS);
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
