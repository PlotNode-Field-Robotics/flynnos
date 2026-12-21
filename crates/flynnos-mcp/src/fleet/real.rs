//! The real `gh`, the real FlynnOS door and the real clock.
//!
//! The door is `flynnos-mcp --join` with a narrow allowlist, the same way the
//! Forge morning note reaches FlynnOS: it joins the running service, so no key
//! is needed here, the kernel records every `device` command, and this agent
//! can search, read, create, ask, comment and use `device`, nothing else.

use super::release::Github;
use super::rollout::{Clock, Dev, Flynn, Hb, Out, Question, RunErr};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64)
    }
    fn sleep(&self, secs: u64) {
        std::thread::sleep(Duration::from_secs(secs));
    }
    fn nonce(&self) -> String {
        // 16 random bytes from the kernel; no guessable fallback
        let mut b = [0u8; 16];
        let ok = std::fs::File::open("/dev/urandom")
            .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b))
            .is_ok();
        if !ok {
            // refuse to make a guessable token: a nonce nobody can match
            return "unavailable".into();
        }
        super::release::hex(&b)
    }
}

// ---- gh ----

pub struct GhCli {
    pub gh: String,
    pub repo: String,
    /// Handed to `gh` in its environment only.
    pub token: Option<String>,
}

impl GhCli {
    /// The token comes from a file (systemd's credential `gh-token`), never
    /// from an argument, and is never printed.
    pub fn new(gh: &str, repo: &str, token_file: Option<&Path>) -> GhCli {
        let token = token_file
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty());
        GhCli {
            gh: gh.into(),
            repo: repo.into(),
            token,
        }
    }

    fn exec(&self, prog: &str, args: &[&str]) -> Result<Vec<u8>, String> {
        let mut c = Command::new(prog);
        c.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let (true, Some(t)) = (prog == self.gh, &self.token) {
            c.env("GH_TOKEN", t);
        }
        let o = c.output().map_err(|e| format!("cannot run {prog}: {e}"))?;
        if o.status.success() {
            Ok(o.stdout)
        } else {
            let e = String::from_utf8_lossy(&o.stderr);
            Err(e
                .lines()
                .next()
                .unwrap_or("failed")
                .chars()
                .take(200)
                .collect())
        }
    }

    fn gh(&self, args: &[&str]) -> Result<Vec<u8>, String> {
        self.exec(&self.gh, args)
    }

    fn json(&self, args: &[&str]) -> Result<Value, String> {
        serde_json::from_slice(&self.gh(args)?).map_err(|e| format!("not JSON: {e}"))
    }
}

/// A tag name or path as `gh` may be given it: no leading dash, plain chars.
fn plain(s: &str) -> Result<&str, String> {
    let ok = !s.is_empty()
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'/'));
    ok.then_some(s)
        .ok_or_else(|| format!("refused an unusual name: {s:?}"))
}

impl Github for GhCli {
    fn release_tags(&self) -> Result<Vec<String>, String> {
        let j = self.json(&["api", &format!("repos/{}/releases?per_page=50", self.repo)])?;
        Ok(j.as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["draft"] == false && r["prerelease"] == false)
            .filter_map(|r| r["tag_name"].as_str().map(str::to_owned))
            .collect())
    }

    fn resolve_tag(&self, tag: &str) -> Result<String, String> {
        // /commits/<ref> peels an annotated tag to its commit
        let j = self.json(&[
            "api",
            &format!("repos/{}/commits/refs/tags/{}", self.repo, plain(tag)?),
        ])?;
        j["sha"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "no sha in the answer".to_owned())
    }

    fn tag_on_main(&self, sha: &str) -> Result<bool, String> {
        let j = self.json(&[
            "api",
            &format!("repos/{}/compare/{}...main", self.repo, plain(sha)?),
        ])?;
        // main is ahead of the tag, or the same commit: the tag is on main
        Ok(matches!(j["status"].as_str(), Some("ahead" | "identical")))
    }

    fn download(&self, tag: &str, names: &[String], dir: &Path) -> Result<(), String> {
        let mut args: Vec<String> = vec![
            "release".into(),
            "download".into(),
            plain(tag)?.into(),
            "-R".into(),
            self.repo.clone(),
            "--clobber".into(),
            "-D".into(),
            dir.to_string_lossy().into_owned(),
        ];
        for n in names {
            args.push("-p".into());
            args.push(plain(n)?.into());
        }
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        self.gh(&a).map(|_| ())
    }

    fn attest(&self, file: &Path, tag: &str, sha: &str) -> Result<(), String> {
        let wf = format!("{}/{}", self.repo, super::release::WORKFLOW);
        let src = format!("refs/tags/{}", plain(tag)?);
        self.gh(&[
            "attestation",
            "verify",
            &file.to_string_lossy(),
            "-R",
            &self.repo,
            "--signer-workflow",
            &wf,
            "--source-ref",
            &src,
            "--source-digest",
            plain(sha)?,
        ])
        .map(|_| ())
    }

    fn file_at_tag(&self, sha: &str, path: &str) -> Result<Vec<u8>, String> {
        self.gh(&[
            "api",
            "-H",
            "Accept: application/vnd.github.raw",
            &format!(
                "repos/{}/contents/{}?ref={}",
                self.repo,
                plain(path)?,
                plain(sha)?
            ),
        ])
    }

    fn tar_member(&self, tarball: &Path, member: &str) -> Result<Vec<u8>, String> {
        self.exec(
            "tar",
            &["-xzOf", &tarball.to_string_lossy(), plain(member)?],
        )
    }

    fn commit_subjects(&self, from: &str, to: &str) -> Result<Vec<String>, String> {
        let j = self.json(&[
            "api",
            &format!(
                "repos/{}/compare/{}...{}",
                self.repo,
                plain(from)?,
                plain(to)?
            ),
        ])?;
        Ok(j["commits"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c["commit"]["message"].as_str())
            .map(|m| m.lines().next().unwrap_or("").to_owned())
            .collect())
    }
}

// ---- the FlynnOS door ----

pub struct McpFlynn {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    id: u64,
    pub epic: String,
    agent: String,
    /// Where planned work is registered for Kora (FT-1367): the
    /// updater's own `planned/` folder, which she reads. `None`: not registered.
    planned_dir: Option<PathBuf>,
}

/// Why a tool call did not give data.
struct ToolErr {
    trouble: String,
    message: String,
}

impl McpFlynn {
    pub fn start(mcp: &str, data: &str, agent: &str, epic: &str) -> Result<McpFlynn, String> {
        let mut child = Command::new(mcp)
            .args([
                "--data",
                data,
                "--agent",
                agent,
                "--read-only",
                "false",
                "--allow-tools",
                "brief,get,find,plan,apply,comment,device",
                "--allow-ops",
                "create,ask",
                "--join",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot start {mcp}: {e}"))?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let out = child.stdout.take().ok_or("no stdout")?;
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
        let mut f = McpFlynn {
            child,
            stdin,
            lines: rx,
            id: 0,
            epic: epic.into(),
            agent: agent.into(),
            planned_dir: None,
        };
        f.rpc(
            "initialize",
            json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"tentacle-fleet","version":"1"}}),
            30,
        )
        .map_err(|e| format!("the FlynnOS door did not answer (is flynnosd running?): {e}"))?;
        f.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        let _ = f.tool("brief", json!({}), 30);
        Ok(f)
    }

    /// Register planned work in Kora's folder (FT-1367).
    pub fn with_planned_dir(mut self, dir: Option<PathBuf>) -> McpFlynn {
        self.planned_dir = dir;
        self
    }

    fn send(&mut self, v: &Value) -> Result<(), String> {
        writeln!(self.stdin, "{v}").map_err(|e| format!("door closed: {e}"))?;
        self.stdin.flush().map_err(|e| format!("door closed: {e}"))
    }

    fn rpc(&mut self, method: &str, params: Value, timeout_s: u64) -> Result<Value, String> {
        self.id += 1;
        let id = self.id;
        self.send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        let end = Instant::now() + Duration::from_secs(timeout_s);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(l) => {
                    if let Some(v) = serde_json::from_str::<Value>(&l)
                        .ok()
                        .filter(|v| v["id"] == id)
                    {
                        return Ok(v);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    return Err(format!("{method}: no answer in {timeout_s}s"));
                }
                Err(RecvTimeoutError::Disconnected) => return Err("the door closed".into()),
            }
        }
    }

    fn tool(&mut self, name: &str, args: Value, timeout_s: u64) -> Result<Value, ToolErr> {
        let te = |m: String| ToolErr {
            trouble: String::new(),
            message: m,
        };
        let r = self
            .rpc(
                "tools/call",
                json!({"name": name, "arguments": args}),
                timeout_s,
            )
            .map_err(te)?;
        if let Some(e) = r.get("error") {
            return Err(te(e["message"].as_str().unwrap_or("error").to_owned()));
        }
        let res = &r["result"];
        let data = res
            .get("structuredContent")
            .cloned()
            .or_else(|| {
                res["content"][0]["text"]
                    .as_str()
                    .and_then(|t| serde_json::from_str(t).ok())
            })
            .unwrap_or(Value::Null);
        if res["isError"] == true {
            let e = data.get("error").unwrap_or(&data);
            return Err(ToolErr {
                trouble: e["trouble"].as_str().unwrap_or("").into(),
                message: e["message"]
                    .as_str()
                    .unwrap_or("the call was refused")
                    .into(),
            });
        }
        Ok(data)
    }

    fn write(&mut self, key: &str, ops: Value) -> Result<(), String> {
        let plan = self
            .tool("plan", json!({"ops": ops}), 60)
            .map_err(|e| format!("plan: {}", e.message))?;
        let id = plan["plan_id"]
            .as_str()
            .ok_or("plan gave no plan_id")?
            .to_owned();
        self.tool("apply", json!({"plan_id": id, "idempotency_key": key}), 60)
            .map(|_| ())
            .map_err(|e| format!("apply: {}", e.message))
    }
}

impl Drop for McpFlynn {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn job_out(j: &Value) -> Out {
    let exit = match j["state"].as_str() {
        Some("done") => j["exit"].as_i64().unwrap_or(-1) as i32,
        _ => -1,
    };
    let mut stderr = j["output"]["stderr"].as_str().unwrap_or("").to_owned();
    if exit == -1 {
        stderr.push_str(&format!(
            "\n(job state: {})",
            j["state"].as_str().unwrap_or("?")
        ));
    }
    Out {
        exit,
        stdout: j["output"]["stdout"].as_str().unwrap_or("").to_owned(),
        stderr,
    }
}

/// Write one planned-work file: temporary file, then rename over, owner
/// only. The name is made from the device and the kind of work, so a later
/// registration of the same work replaces the earlier one.
pub fn write_planned(dir: &Path, w: &kora_core::planned::Window) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    w.check()?;
    let name = format!("{}-{}.window", w.device, w.what);
    let tmp = dir.join(format!(".{name}.tmp"));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("planned work file: {e}"))?;
    f.write_all(w.to_text().as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(|e| format!("planned work file: {e}"))?;
    std::fs::rename(&tmp, dir.join(name)).map_err(|e| format!("planned work file: {e}"))
}

impl Flynn for McpFlynn {
    fn planned(&mut self, dev: &Dev, what: &str, units: &[&str], minutes: u32) {
        let Some(dir) = self.planned_dir.clone() else {
            return;
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        let w = kora_core::planned::Window {
            who: "fleet-updater".into(),
            what: what.into(),
            device: dev.id.clone(),
            units: units.iter().map(|u| (*u).to_string()).collect(),
            start_ms: now,
            end_ms: now + i64::from(minutes.min(30)) * 60_000,
        };
        // best effort: a window that cannot be written is no window
        let _ = write_planned(&dir, &w);
    }

    fn devices(&mut self) -> Result<Vec<Dev>, String> {
        let r = self
            .tool("get", json!({"ids": ["@devices"]}), 60)
            .map_err(|e| e.message)?;
        let f = &r["items"][0]["fields"];
        let rows = f["listed"].as_array().or_else(|| f["devices"].as_array());
        Ok(rows
            .into_iter()
            .flatten()
            .filter(|d| d["reach"] == "ssh" && d["state"] == "ready")
            .filter_map(|d| {
                Some(Dev {
                    id: d["id"].as_str()?.to_owned(),
                    name: d["name"].as_str()?.to_owned(),
                })
            })
            .collect())
    }

    fn run(&mut self, dev: &Dev, cmd: &str, why: &str, limit_min: u32) -> Result<Out, RunErr> {
        let start = Instant::now();
        let first = self.tool(
            "device",
            json!({"do":"run","device":dev.id,"command":cmd,"why":why,"wait_s":45,"limit_min":limit_min}),
            90,
        );
        let mut j = match first {
            Ok(j) => j,
            Err(e) if e.trouble == "device_off" => return Err(RunErr::Off(e.message)),
            Err(e) => return Err(RunErr::Other(e.message)),
        };
        while j["state"] == "running" {
            if start.elapsed() > Duration::from_secs(u64::from(limit_min) * 60 + 90) {
                return Err(RunErr::Other(
                    "the command is still running past its limit".into(),
                ));
            }
            let job = j["job"].as_str().unwrap_or("").to_owned();
            j = self
                .tool("device", json!({"do":"check","job":job,"wait_s":45}), 90)
                .map_err(|e| {
                    if e.trouble == "device_off" {
                        RunErr::Off(e.message)
                    } else {
                        RunErr::Other(e.message)
                    }
                })?;
        }
        Ok(job_out(&j))
    }

    fn heartbeat(&mut self, dev_id: &str) -> Result<Option<Hb>, String> {
        let r = self
            .tool("get", json!({"ids": ["@kora/health"]}), 60)
            .map_err(|e| e.message)?;
        let rows = r["items"][0]["fields"]["devices"].as_array();
        Ok(rows
            .into_iter()
            .flatten()
            .find(|d| d["device"] == dev_id)
            .and_then(|d| {
                Some(Hb {
                    version: d["tentacle_version"].as_str()?.to_owned(),
                    age_s: d["heartbeat_age_s"].as_i64()?,
                })
            }))
    }

    fn file_ticket(&mut self, key: &str, subject: &str, body: &str) -> Result<(), String> {
        self.write(
            key,
            json!([{"op":"create","kind":"task","fields":{
                "subject": subject, "body": body, "category": "flynnos.devices",
                "tags": ["tentacle","auto-update"], "priority": "high"}}]),
        )
    }

    fn status_update(&mut self, key: &str, title: &str, body: &str) -> Result<(), String> {
        self.write(
            key,
            json!([{"op":"create","kind":"status_update","fields":{"title": title, "body": body}}]),
        )
    }

    fn comment(&mut self, key: &str, ticket: &str, body: &str) -> Result<(), String> {
        self.tool(
            "comment",
            json!({"id": ticket, "body": body, "idempotency_key": key}),
            60,
        )
        .map(|_| ())
        .map_err(|e| e.message)
    }

    fn question(&mut self, id: &str) -> Result<Option<Question>, String> {
        let g = self
            .tool("get", json!({"ids":[id],"view":"full"}), 60)
            .map_err(|e| e.message)?;
        let it = &g["items"][0];
        if it["kind"] != "question" || it["id"].as_str() != Some(id) {
            return Ok(None);
        }
        let answer = it["fields"]["answer"]
            .as_str()
            .map(str::to_owned)
            .filter(|a| !a.trim().is_empty());
        let h = self
            .tool("get", json!({"ids":[id],"view":"history"}), 60)
            .map_err(|e| e.message)?;
        let hist = h["items"][0]["history"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let seq = |h: &Value| h["seq"].as_u64().unwrap_or(0);
        // the creator: the oldest change of the item
        let ours = hist
            .iter()
            .min_by_key(|h| seq(h))
            .is_some_and(|h| h["agent"].as_str() == Some(self.agent.as_str()));
        // the owner: the newest change that wrote an answer was made with the
        // owner role. Relayed words, agents and connectors have other roles
        // (and cannot write `answer` at all), so anything else is refused.
        let by_owner = answer.is_some()
            && hist
                .iter()
                .filter(|h| {
                    !h["to"]["answer"].is_null()
                        || h["changed"]
                            .as_array()
                            .is_some_and(|c| c.iter().any(|x| x == "answer"))
                })
                .max_by_key(|h| seq(h))
                .is_some_and(|h| h["role"].as_str() == Some("owner"));
        Ok(Some(Question {
            id: id.to_owned(),
            answer,
            ours,
            by_owner,
        }))
    }

    fn ask(&mut self, key: &str, nonce: &str, subject: &str, body: &str) -> Result<(), String> {
        if nonce.len() < 32 {
            return Err("no random nonce available; not asking".into());
        }
        self.write(
            key,
            json!([{"op":"ask","fields":{"subject": subject, "body": body,
                "choices": ["approve", "not now"]}}]),
        )
    }

    fn find_ask(&mut self, nonce: &str) -> Result<Option<String>, String> {
        if nonce.len() < 32 {
            return Err("no random nonce to look for".into());
        }
        let r = self
            .tool("find", find_ask_args(nonce), 60)
            .map_err(|e| e.message)?;
        for id in ask_ids(&r, nonce) {
            if let Some(q) = self.question(&id)?
                && q.ours
            {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }
}

/// The find request that looks a question up again by its nonce. FlynnOS find
/// rows carry no subject unless `fields` asks for it, and the text search
/// needs every word to match as part of a word (the nonce is one word).
pub fn find_ask_args(nonce: &str) -> Value {
    json!({"queries":[{"kinds":["question"],"text": nonce,"state":"any",
        "fields":["subject"],"limit":5}]})
}

/// The ids of find rows whose subject holds the whole nonce.
pub fn ask_ids(r: &Value, nonce: &str) -> Vec<String> {
    r["results"][0]["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| {
            ["subject", "title"]
                .iter()
                .any(|k| row[*k].as_str().is_some_and(|s| s.contains(nonce)))
        })
        .filter_map(|row| row["id"].as_str().map(str::to_owned))
        .collect()
}

/// Where the work folder is made and cleaned.
pub fn work_dir(base: &Path) -> PathBuf {
    base.join("work")
}

#[cfg(test)]
mod ask_tests {
    use super::*;

    #[test]
    fn find_asks_for_the_subject_field() {
        let n = "1b21e8d0620f75d43931bd01423b0000";
        let a = find_ask_args(n);
        assert_eq!(a["queries"][0]["fields"], json!(["subject"]));
        assert_eq!(a["queries"][0]["text"], n);
    }

    #[test]
    fn rows_match_on_the_whole_nonce_only() {
        let n = "1b21e8d0620f75d43931bd01423b0000";
        let r = json!({"results":[{"rows":[
            {"id":"FT-1","subject": format!("HA Tentacle app 0.1.8? [{n}]")},
            {"id":"FT-2","subject": "HA Tentacle app 0.1.8? [1b21e8d0620f75d43931bd01423b]"},
            {"id":"FT-3"}
        ]}]});
        assert_eq!(ask_ids(&r, n), vec!["FT-1".to_owned()]);
    }
}

#[cfg(test)]
mod planned_tests {
    use super::*;
    use kora_core::planned::Window;
    use std::os::unix::fs::PermissionsExt;

    fn window(device: &str, minutes: i64) -> Window {
        Window {
            who: "fleet-updater".into(),
            what: "update".into(),
            device: device.into(),
            units: vec!["tentacle.service".into()],
            start_ms: 1_800_000_000_000,
            end_ms: 1_800_000_000_000 + minutes * 60_000,
        }
    }

    #[test]
    fn a_window_is_written_for_kora_to_read_back_owner_only() {
        let d = std::env::temp_dir().join(format!("planned-w-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let w = window("DV-13", 25);
        write_planned(&d, &w).unwrap();
        let p = d.join("DV-13-update.window");
        let text = std::fs::read_to_string(&p).unwrap();
        assert_eq!(Window::parse(&text).unwrap(), w);
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // the same work again replaces the file; no half-written file stays
        write_planned(&d, &window("DV-13", 20)).unwrap();
        let names: Vec<String> = std::fs::read_dir(&d)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["DV-13-update.window".to_string()]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_window_that_would_not_be_believed_is_not_written() {
        let d = std::env::temp_dir().join(format!("planned-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert!(write_planned(&d, &window("DV-13", 90)).is_err(), "too long");
        assert!(write_planned(&d, &window("not a device", 10)).is_err());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&d);
    }
}
