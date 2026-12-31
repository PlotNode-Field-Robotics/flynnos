//! The real `gh`, the real FlynnOS door and the real clock.
//!
//! The door is `flynnos-mcp --join` with a narrow allowlist, the same way the
//! Forge morning note reaches FlynnOS: it joins the running service, so no key
//! is needed here, the kernel records every `device` command, and this agent
//! can search, read, create, close (a question nobody answered, with a reason), comment and
//! use `device`, nothing else.
//! A repeat of a problem with an open ticket is a comment on it (FT-2007).

use super::release::Github;
use super::rollout::{Clock, Dev, Flynn, Hb, Out, Question, RunErr};
use flynnos_items::store::MAX_COMMENT_CHARS;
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
    /// Every page: the repository has other releases too, and the newest
    /// Tentacle must not drop off the first one.
    fn release_tags(&self) -> Result<Vec<String>, String> {
        const PER_PAGE: usize = 100;
        let mut tags = Vec::new();
        for page in 1..=50 {
            let j = self.json(&[
                "api",
                &format!(
                    "repos/{}/releases?per_page={PER_PAGE}&page={page}",
                    self.repo
                ),
            ])?;
            let list = j.as_array().ok_or("the release list is not a list")?;
            tags.extend(
                list.iter()
                    .filter(|r| r["draft"] == false && r["prerelease"] == false)
                    .filter_map(|r| r["tag_name"].as_str().map(str::to_owned)),
            );
            if list.len() < PER_PAGE {
                return Ok(tags);
            }
        }
        Err("the release list does not end".into())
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

/// The tools and the op kinds the updater's door allows. A test keeps the
/// door narrow: no `ask`, no `release`, nothing that answers.
pub const DOOR_TOOLS: &str = "brief,get,find,plan,apply,comment,device";
pub const DOOR_OPS: &str = "create,close";

pub struct McpFlynn {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    id: u64,
    pub epic: String,
    agent: String,
    /// Where planned work is registered for Kora (FT-1367): the
    /// updater's own `planned/` folder, which she reads. `None`: not registered.
    planned: Option<PlannedFiles>,
    /// What [`McpFlynn::start_with`] was given, to open the door again.
    door: (String, String, bool),
    /// The door closed under a read of the device list.
    gone: bool,
    /// The handle the last `brief` gave, sent on every other call so the
    /// freshness gate knows who has oriented (F-070).
    session: Option<String>,
}

/// How long the start of a run waits for a door that closed or cannot be
/// reached: flynnosd restarts itself for a new build (FT-1863).
const DOOR_PATIENCE: Duration = Duration::from_secs(60);
const DOOR_PAUSE: Duration = Duration::from_secs(2);
const NO_ANSWER: &str = "the FlynnOS door did not answer";

/// Did the door close, or not open? Anything else is an answer.
fn door_gone(e: &str) -> bool {
    e.starts_with("door closed")
        || e == "the door closed"
        || e.starts_with(NO_ANSWER)
        || e.starts_with(crate::hub::LOST_CALL)
}

/// `f` again while the door is gone, for at most [`DOOR_PATIENCE`].
fn patiently<T>(mut f: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let end = Instant::now() + DOOR_PATIENCE;
    loop {
        match f() {
            Err(e) if door_gone(&e) && Instant::now() + DOOR_PAUSE < end => {
                std::thread::sleep(DOOR_PAUSE);
            }
            r => return r,
        }
    }
}

/// Why a tool call did not give data.
struct ToolErr {
    /// The refusal's code, such as `orient_required`; empty when it had none.
    code: String,
    trouble: String,
    message: String,
}

impl McpFlynn {
    pub fn start(mcp: &str, data: &str, agent: &str, epic: &str) -> Result<McpFlynn, String> {
        patiently(|| Self::start_with(mcp, data, agent, epic, true))
    }

    /// `narrow` is the real door: joins the running service with the
    /// allowlist [`DOOR_TOOLS`] / [`DOOR_OPS`]. Without it (tests only) the
    /// server runs on its own data file with no allowlist, so a test can talk
    /// to the real tools without a running service.
    pub fn start_with(
        mcp: &str,
        data: &str,
        agent: &str,
        epic: &str,
        narrow: bool,
    ) -> Result<McpFlynn, String> {
        let mut args = vec!["--data", data, "--agent", agent, "--read-only", "false"];
        if narrow {
            args.extend([
                "--allow-tools",
                DOOR_TOOLS,
                "--allow-ops",
                DOOR_OPS,
                "--join",
            ]);
        }
        let mut child = Command::new(mcp)
            .args(args)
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
            planned: None,
            door: (mcp.into(), data.into(), narrow),
            gone: false,
            session: None,
        };
        f.rpc(
            "initialize",
            json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"tentacle-fleet","version":"1"}}),
            30,
        )
        .map_err(|e| format!("{NO_ANSWER} (is flynnosd running?): {e}"))?;
        f.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .map_err(|e| format!("{NO_ANSWER}: {e}"))?;
        f.orient();
        Ok(f)
    }

    /// A new door in place of one that closed.
    fn reopen(&mut self) -> Result<(), String> {
        let (mcp, data, narrow) = self.door.clone();
        let mut new = Self::start_with(&mcp, &data, &self.agent, &self.epic, narrow)?;
        std::mem::swap(&mut self.child, &mut new.child);
        std::mem::swap(&mut self.stdin, &mut new.stdin);
        std::mem::swap(&mut self.lines, &mut new.lines);
        self.id = new.id;
        self.session = new.session.take();
        self.gone = false;
        Ok(())
    }

    /// Register planned work in Kora's folder (FT-1367).
    pub fn with_planned_dir(mut self, dir: Option<PathBuf>) -> McpFlynn {
        self.planned = dir.map(PlannedFiles::new);
        self
    }

    /// One tool call, for tests and tools that talk to the real server.
    pub fn call(&mut self, name: &str, args: Value) -> Result<Value, String> {
        self.tool(name, args, 60).map_err(|e| e.message)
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

    /// `brief`, keeping the session it gives. A brief that fails changes
    /// nothing: the gate warns and the calls go on.
    fn orient(&mut self) {
        let args = match &self.session {
            Some(s) => json!({"session": s}),
            None => json!({}),
        };
        if let Ok(b) = self.tool_once("brief", args, 30)
            && let Some(s) = b["session"].as_str()
        {
            self.session = Some(s.to_owned());
        }
    }

    /// One tool call with the session on it. Refused as not oriented: brief
    /// once and send it again (nothing was applied).
    fn tool(&mut self, name: &str, args: Value, timeout_s: u64) -> Result<Value, ToolErr> {
        let with_session = |session: &Option<String>| {
            let mut a = args.clone();
            if let (Some(s), Some(o)) = (session, a.as_object_mut()) {
                o.insert("session".into(), json!(s));
            }
            a
        };
        match self.tool_once(name, with_session(&self.session), timeout_s) {
            Err(e) if e.code == "orient_required" => {
                self.orient();
                self.tool_once(name, with_session(&self.session), timeout_s)
            }
            r => r,
        }
    }

    fn tool_once(&mut self, name: &str, args: Value, timeout_s: u64) -> Result<Value, ToolErr> {
        let te = |m: String| ToolErr {
            code: String::new(),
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
                code: e["code"].as_str().unwrap_or("").into(),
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

/// The tags of every ticket the updater files.
const TICKET_TAGS: [&str; 2] = ["tentacle", "auto-update"];
/// The line of a ticket's body that says which problem it is about.
const PROBLEM_LINE: &str = "updater-problem: ";
/// The line that says which report made it; a comment ends its first line so.
const KEY_LINE: &str = "updater-key: ";
/// How a comment about a repeat begins.
const SEEN: &str = "Seen again";

/// The problem a ticket key is about: the key without its release version
/// and its time, so the same trouble on the same device is one problem.
fn problem_of(key: &str) -> String {
    let changes = |p: &&str| {
        let digit = p.starts_with(|c: char| c.is_ascii_digit());
        // a version (1.2.3, or the line 1.2), or a time in milliseconds
        digit && (p.contains('.') || (p.len() >= 12 && p.bytes().all(|b| b.is_ascii_digit())))
    };
    key.strip_prefix("tentacle-update-")
        .unwrap_or(key)
        .split('-')
        .filter(|p| !changes(p))
        .collect::<Vec<_>>()
        .join("-")
}

impl McpFlynn {
    /// The newest open ticket of the updater with the line `problem`, and
    /// its body. Failing that, the newest one from before there were such
    /// lines whose subject is exactly `subject`. `None` also when it cannot
    /// be searched.
    fn open_ticket(&mut self, problem: &str, subject: &str) -> Option<(String, String)> {
        let mut query = json!({"kinds": ["task"], "state": "open",
            "filter": {"tags": TICKET_TAGS},
            "fields": ["subject", "body"], "order": "-id", "limit": 50});
        let mut unmarked = None;
        loop {
            let args = json!({"queries": [query.clone()], "max_bytes": 200_000});
            let r = self.tool("find", args, 60).ok()?;
            let page = &r["results"][0];
            for row in page["rows"].as_array()? {
                let (Some(id), Some(body)) = (row["id"].as_str(), row["body"].as_str()) else {
                    continue;
                };
                if body.lines().any(|l| l.trim_end() == problem) {
                    return Some((id.to_owned(), body.to_owned()));
                }
                let old = !body.lines().any(|l| l.starts_with(PROBLEM_LINE));
                if unmarked.is_none() && old && row["subject"] == subject {
                    unmarked = Some((id.to_owned(), body.to_owned()));
                }
            }
            match page["next_cursor"].as_str() {
                Some(c) => query["cursor"] = json!(c),
                None => return unmarked,
            }
        }
    }

    /// Add one more sighting to the ticket `id`. A report already on it
    /// (the same key) adds nothing, as filing it twice added nothing.
    fn seen_again(
        &mut self,
        id: &str,
        first: &str,
        key: &str,
        subject: &str,
        body: &str,
    ) -> Result<(), String> {
        let line = format!("{KEY_LINE}{key}");
        if first.lines().any(|l| l.trim_end() == line) {
            return Ok(());
        }
        let h = self
            .tool(
                "get",
                json!({"ids": [id], "view": "history", "max_bytes": 200_000}),
                60,
            )
            .map_err(|e| e.message)?;
        let said: Vec<&str> = h["items"][0]["history"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["op"] == "comment")
            .filter_map(|r| r["body"].as_str()?.lines().next())
            .filter(|l| l.starts_with(SEEN))
            .collect();
        let end = format!(" {line}");
        if said.iter().any(|l| l.ends_with(&end)) {
            return Ok(());
        }
        // the ticket itself is the first sighting
        let n = said.len() + 2;
        let text = format!("{SEEN} ({n} times in all). {line}\n\n{subject}\n\n{body}");
        // a longer comment is refused, and the report would be filed as a
        // second ticket; the key line is first, so it is never cut off
        let text: String = text.chars().take(MAX_COMMENT_CHARS).collect();
        self.tool(
            "comment",
            json!({"id": id, "body": text, "idempotency_key": format!("seen-{key}")}),
            60,
        )
        .map(|_| ())
        .map_err(|e| e.message)
    }
}

/// How much of a job's output is asked for: the most the `device` tool gives.
const OUTPUT_BYTES: u32 = 100_000;

fn run_args(device: &str, cmd: &str, why: &str, limit_min: u32) -> Value {
    json!({"do":"run","device":device,"command":cmd,"why":why,"wait_s":45,
        "limit_min":limit_min,"max_bytes":OUTPUT_BYTES})
}

fn check_args(job: &str) -> Value {
    json!({"do":"check","job":job,"wait_s":45,"max_bytes":OUTPUT_BYTES})
}

/// Wait for a job to end. A poll that fails says nothing about the job (it is
/// detached and goes on), so it is asked again until the time limit; only an
/// answer that cannot change ends the wait.
fn follow(
    mut j: Value,
    mut check: impl FnMut(&str) -> Result<Value, ToolErr>,
    late: impl Fn() -> bool,
    mut pause: impl FnMut(),
) -> Result<Value, RunErr> {
    let job = j["job"].as_str().unwrap_or("").to_owned();
    while j["state"] == "running" {
        if late() {
            return Err(RunErr::Other(
                "the command is still running past its limit".into(),
            ));
        }
        match check(&job) {
            Ok(next) => j = next,
            Err(e) if e.trouble == "device_off" => return Err(RunErr::Off(e.message)),
            Err(e)
                if matches!(e.trouble.as_str(), "no_such_job" | "not_the_same_device")
                    || e.message.starts_with("door closed")
                    || e.message == "the door closed" =>
            {
                return Err(RunErr::Other(e.message));
            }
            Err(e) => {
                if late() {
                    return Err(RunErr::Other(e.message));
                }
                pause();
            }
        }
    }
    Ok(j)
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
        cut: j["output"]["stdout_cut"].is_string(),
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

/// The planned-work windows this run opened, in the folder Kora reads.
pub struct PlannedFiles {
    dir: PathBuf,
    open: Vec<kora_core::planned::Window>,
}

impl PlannedFiles {
    pub fn new(dir: PathBuf) -> PlannedFiles {
        PlannedFiles {
            dir,
            open: Vec::new(),
        }
    }

    /// Work starts on a device: a window from `now_ms` for `minutes` (at most
    /// 30). Best effort: a window that cannot be written is no window.
    pub fn open(&mut self, device: &str, what: &str, units: &[&str], now_ms: i64, minutes: u32) {
        let w = kora_core::planned::Window {
            who: "fleet-updater".into(),
            what: what.into(),
            device: device.into(),
            units: units.iter().map(|u| (*u).to_string()).collect(),
            start_ms: now_ms,
            end_ms: now_ms + i64::from(minutes.min(30)) * 60_000,
        };
        if write_planned(&self.dir, &w).is_ok() {
            self.open
                .retain(|o| o.device != w.device || o.what != w.what);
            self.open.push(w);
        }
    }

    /// The work on a device is over (FT-1435): every window opened for it now
    /// ends `settle_s` seconds after `now_ms`, or sooner if it already did.
    pub fn over(&mut self, device: &str, now_ms: i64, settle_s: u32) {
        let dir = &self.dir;
        self.open.retain(|w| {
            if w.device != device {
                return true;
            }
            let mut w = w.clone();
            w.end_ms = w.end_ms.min(now_ms + i64::from(settle_s) * 1000);
            // best effort: what cannot be rewritten still ends by itself
            let _ = write_planned(dir, &w);
            false
        });
    }
}

fn unix_ms() -> i64 {
    SystemClock.now_ms()
}

impl Flynn for McpFlynn {
    fn planned(&mut self, dev: &Dev, what: &str, units: &[&str], minutes: u32) {
        if let Some(p) = &mut self.planned {
            p.open(&dev.id, what, units, unix_ms(), minutes);
        }
    }

    fn planned_over(&mut self, dev: &Dev, settle_s: u32) {
        if let Some(p) = &mut self.planned {
            p.over(&dev.id, unix_ms(), settle_s);
        }
    }

    fn devices(&mut self) -> Result<Vec<Dev>, String> {
        // a read: asking again is safe, over a new door
        let r = patiently(|| {
            if self.gone {
                self.reopen()?;
            }
            let r = self
                .tool("get", json!({"ids": ["@devices"]}), 60)
                .map_err(|e| e.message);
            self.gone = r.as_ref().is_err_and(|e| door_gone(e));
            r
        })?;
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
        let first = self.tool("device", run_args(&dev.id, cmd, why, limit_min), 90);
        let first = match first {
            Ok(j) => j,
            Err(e) if e.trouble == "device_off" => return Err(RunErr::Off(e.message)),
            Err(e) => return Err(RunErr::Other(e.message)),
        };
        let limit = Duration::from_secs(u64::from(limit_min) * 60 + 90);
        follow(
            first,
            |job| self.tool("device", check_args(job), 90),
            || start.elapsed() > limit,
            || std::thread::sleep(Duration::from_secs(5)),
        )
        .map(|j| job_out(&j))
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

    /// One open ticket for each problem and device (FT-2007): a repeat is a
    /// comment on it. No open one, or any trouble on the way to it, files a
    /// ticket as before, so a report is never lost. A closed ticket is not
    /// looked at: what recurs after it is filed anew.
    fn file_ticket(&mut self, key: &str, subject: &str, body: &str) -> Result<(), String> {
        let problem = format!("{PROBLEM_LINE}{}", problem_of(key));
        if let Some((id, first)) = self.open_ticket(&problem, subject)
            && self.seen_again(&id, &first, key, subject, body).is_ok()
        {
            return Ok(());
        }
        let body = format!("{problem}\n{KEY_LINE}{key}\n\n{body}");
        let ops = |category: &str| {
            json!([{"op":"create","kind":"task","fields":{
                "subject": subject, "body": body, "category": category,
                "tags": TICKET_TAGS, "priority": "high"}}])
        };
        match self.write(key, ops("flynnos.devices")) {
            // refused before anything was written, as when the category is
            // archived: a report is never lost for where it would be filed
            Err(e) if e.starts_with("plan: ") => self.write(key, ops("unsorted")),
            done => done,
        }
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
        let subject = it["fields"]["subject"].as_str().unwrap_or("").to_owned();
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
        Ok(Some(Question {
            id: id.to_owned(),
            answer,
            ours,
            subject,
            closed: it["state"] == "closed",
        }))
    }

    fn retire_question(&mut self, key: &str, id: &str, reason: &str) -> Result<(), String> {
        // read it again right before: still a question, still without an
        // answer, and the version to close against
        let g = self
            .tool("get", json!({"ids":[id]}), 60)
            .map_err(|e| e.message)?;
        let it = &g["items"][0];
        if it["kind"] != "question" || it["id"].as_str() != Some(id) {
            return Err("not a question".into());
        }
        if it["fields"]["answer"]
            .as_str()
            .is_some_and(|a| !a.trim().is_empty())
        {
            return Err("it has an answer; not touched".into());
        }
        let v = it["v"].as_str().ok_or("no version on the item")?.to_owned();
        self.write(
            key,
            json!([{"op":"close","id":id,"expected_version":v,
                "status":"dropped","reason":reason}]),
        )
    }
}

/// Where the work folder is made and cleaned.
pub fn work_dir(base: &Path) -> PathBuf {
    base.join("work")
}

#[cfg(test)]
mod poll_tests {
    use super::*;

    fn lost(trouble: &str) -> ToolErr {
        ToolErr {
            code: String::new(),
            trouble: trouble.into(),
            message: "synthetic".into(),
        }
    }

    fn done() -> Value {
        json!({"job":"J-1","state":"done","exit":0,"output":{"stdout":"ok"}})
    }

    fn running() -> Value {
        json!({"job":"J-1","state":"running"})
    }

    #[test]
    fn a_lost_poll_is_asked_again_about_the_same_job() {
        let mut answers = vec![Ok(done()), Err(lost("connection_broke")), Err(lost(""))];
        let mut asked = Vec::new();
        let j = follow(
            running(),
            |job| {
                asked.push(job.to_owned());
                answers.pop().unwrap()
            },
            || false,
            || {},
        );
        assert_eq!(job_out(&j.ok().unwrap()).exit, 0);
        assert_eq!(asked, ["J-1", "J-1", "J-1"]);
    }

    #[test]
    fn an_answer_that_cannot_change_ends_the_wait() {
        let off = follow(running(), |_| Err(lost("device_off")), || false, || {});
        assert!(matches!(off, Err(RunErr::Off(_))));
        let mut n = 0;
        let gone = follow(
            running(),
            |_| {
                n += 1;
                Err(lost("no_such_job"))
            },
            || false,
            || {},
        );
        assert!(matches!(gone, Err(RunErr::Other(_))));
        assert_eq!(n, 1);
        let late = follow(running(), |_| Ok(running()), || true, || {});
        assert!(matches!(late, Err(RunErr::Other(_))));
    }

    #[test]
    fn the_whole_output_is_asked_for_and_a_cut_one_is_marked() {
        assert_eq!(run_args("DV-1", "true", "w", 2)["max_bytes"], 100_000);
        assert_eq!(check_args("J-1")["max_bytes"], 100_000);
        assert!(!job_out(&done()).cut);
        let mut j = done();
        j["output"]["stdout_cut"] = json!("200000 bytes in all, only the last 100000 are here");
        assert!(job_out(&j).cut);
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

#[cfg(test)]
mod release_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// FT-1582: a release past the first page is seen.
    #[test]
    fn every_page_of_releases_is_read() {
        let d = std::env::temp_dir().join(format!("fleet-pages-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let entry = |t: &str| json!({"tag_name": t, "draft": false, "prerelease": false});
        let first: Vec<Value> = (0..100).map(|i| entry(&format!("other-v{i}"))).collect();
        std::fs::write(d.join("1"), Value::from(first).to_string()).unwrap();
        std::fs::write(d.join("2"), json!([entry("tentacle-v0.3.51")]).to_string()).unwrap();
        let gh = d.join("gh");
        std::fs::write(
            &gh,
            format!("#!/bin/sh\ncat '{}'/\"${{2##*page=}}\"\n", d.display()),
        )
        .unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let tags = GhCli::new(gh.to_str().unwrap(), "o/r", None)
            .release_tags()
            .unwrap();
        assert_eq!(tags.len(), 101);
        assert_eq!(tags.last().map(String::as_str), Some("tentacle-v0.3.51"));
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod door_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// FT-1863: the service restarts while a run begins: not there at first,
    /// then closed under the read of the device list.
    #[test]
    fn a_door_that_closes_at_the_start_of_a_run_is_opened_again() {
        let d = std::env::temp_dir().join(format!("fleet-door-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mcp = d.join("mcp");
        std::fs::write(
            &mcp,
            r#"#!/bin/sh
n=$(($(cat "$0.n" 2>/dev/null || echo 0) + 1))
echo "$n" > "$0.n"
[ "$n" -eq 1 ] && exit 1
while read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *@devices*)
      [ "$n" -eq 2 ] && exit 0
      printf '{"jsonrpc":"2.0","id":%s,"result":{"structuredContent":{"items":[{"fields":{"listed":[{"id":"DV-1","name":"box","reach":"ssh","state":"ready"}]}}]}}}\n' "$id" ;;
    *'"id":'*) printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
  esac
done
"#,
        )
        .unwrap();
        std::fs::set_permissions(&mcp, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut f = McpFlynn::start(mcp.to_str().unwrap(), "data", "a", "FT-1").unwrap();
        let devs = f.devices().unwrap();
        assert_eq!(devs.len(), 1);
        assert_eq!(devs[0].id, "DV-1");
        assert_eq!(std::fs::read_to_string(d.join("mcp.n")).unwrap(), "3\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_problem_is_named_without_its_release_and_time() {
        for (key, problem) in [
            ("tentacle-update-fail-0.1.8-DV-6", "fail-DV-6"),
            ("tentacle-update-stuck-0.1.8-DV-6-71", "stuck-DV-6-71"),
            ("tentacle-update-behind-off-0.1-DV-6", "behind-off-DV-6"),
            (
                "tentacle-update-behind-held-0.1-DV-6-1800000000000",
                "behind-held-DV-6",
            ),
        ] {
            assert_eq!(problem_of(key), problem, "{key}");
        }
    }

    #[test]
    fn a_refusal_is_not_asked_again() {
        assert!(!door_gone("the call was refused"));
        // the joined client's own words for a restart under a call
        let lost: Value = serde_json::from_str(&crate::hub::lost_call("1")).unwrap();
        assert!(door_gone(lost["error"]["message"].as_str().unwrap()));
        let mut calls = 0;
        let r: Result<(), String> = patiently(|| {
            calls += 1;
            Err("not allowed".into())
        });
        assert_eq!((r.is_err(), calls), (true, 1));
    }
}
