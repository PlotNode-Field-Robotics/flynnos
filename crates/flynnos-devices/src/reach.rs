//! Reaching a device over plain SSH (HydraP0id, F-084).
//!
//! One normal key, made and kept on this box, lets FlynnOS in on every device
//! of the list. Every command becomes a **job on the device**: a small script
//! starts it in its own session, so it can't hang on a question, outlives a
//! dropped connection and the chat that asked, and can be checked or stopped
//! later from anywhere. A quick command is a job whose answer is waited for.
//!
//! - The command itself travels on stdin, never on a command line: nothing to
//!   quote, and it never shows in a process list.
//! - The time limit is kept on the device, so it holds without this box.
//! - `ssh` runs with nothing from a user's own setup and one known-hosts file
//!   per device: the first contact is remembered, a changed identity is
//!   refused in plain words.

use crate::mask::{MASK, Masker};
use crate::plugin::{Credentials, NoCredentials};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::ToSocketAddrs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The longest one call waits for a command, in seconds (the connector ends
/// any call at 60).
pub const WAIT_MAX_S: u32 = 45;
/// How long a call waits when it does not say.
pub const WAIT_DEFAULT_S: u32 = 30;
/// The time limit of a command that does not set one, in minutes.
pub const LIMIT_DEFAULT_MIN: u32 = 60;
/// The longest time limit, in minutes.
pub const LIMIT_MAX_MIN: u32 = 24 * 60;
/// The longest command text, in bytes.
pub const MAX_COMMAND: usize = 64 * 1024;
/// How much of each output stream one answer carries, from its end.
pub const OUTPUT_DEFAULT: usize = 12_000;
pub const OUTPUT_MAX: usize = 100_000;
/// How much more than asked for the device sends from before the cut, so a
/// secret the cut falls into arrives whole and is masked before the text is
/// cut to size (FT-1608). Longer than any private key in use.
const LOOK_BACK: usize = 16 * 1024;
/// How large one output file of a job may grow on the device, in bytes,
/// before the job is ended (FT-1610).
pub const OUTPUT_FILE_MAX: u64 = 200_000_000;
/// The most one `ssh` may answer: a screen's pictures are the biggest.
pub(crate) const ANSWER_MAX: usize = 2_000_000;
/// How many calls reach devices at once before new work is refused: the
/// backstop under the waiting line ([`crate::line`]). A check or a stop of a
/// job counts towards it and is never refused by it.
const IN_FLIGHT_MAX: usize = 12;
const _: () = assert!(crate::line::TOTAL_AT_ONCE + crate::line::LOOKS_TOTAL < IN_FLIGHT_MAX);
/// How long one address gets to answer.
const CONNECT: Duration = Duration::from_secs(3);

/// The device side. It holds no single quote, so it can sit inside one pair.
/// `$1` verb, `$2` job, `$3` wait seconds, `$4` limit seconds, `$5` bytes,
/// `$6` (start only) the most bytes one output file may hold.
///
/// - `T` (set in front of the script) is when the ledger wrote the job down,
///   or empty. Job numbers repeat after a ledger restore; this never does, so
///   a folder with another `T` is another job's (FT-1613). Folders from
///   before have none and are read as they are. `start` moves another job's
///   folder aside, and runs nothing while that job still runs.
/// - `same`: a boot marker that can move while the device runs (the boot time
///   of a Mac, which older jobs hold) or is missing proves nothing; `mine`
///   then decides alone (FT-1606).
/// - `check` and `stop` write nothing they depend on, and the reasons a job
///   can end for are written before it starts and only renamed later: all of
///   it works on a full disk (FT-1610).
/// - `start` runs nothing unless the whole job could be written down
///   (FT-1609).
const SCRIPT: &str = r#"umask 077
J="$HOME/.hydrap0id/jobs"; D="$J/$2"; W=$3; L=$4; M=$5; WHY=
boot() { cat /proc/sys/kernel/random/boot_id 2>/dev/null || sysctl -n kern.bootsessionuuid 2>/dev/null; }
same() {
  B=$(cat "$D/boot" 2>/dev/null); case "$B" in ""|*"sec ="*) return 0 ;; esac
  N=$(boot); [ -z "$N" ] || [ "$B" = "$N" ]
}
alive() { P=$(cat "$D/pid" 2>/dev/null) && [ -n "$P" ] && same && mine; }
mine() {
  if [ -r "/proc/$P/cmdline" ]; then A=$(tr "\0" " " < "/proc/$P/cmdline"); else A=$(ps -o args= -p "$P" 2>/dev/null); fi
  case "$A" in *"$D/run"*) return 0 ;; esac
  return 1
}
hit() { kill -s "$1" -- "-$P" 2>/dev/null; sudo -n kill -s "$1" -- "-$P" 2>/dev/null; }
hold() {
  E=$(( $(date +%s) + $1 ))
  while [ ! -f "$D/exit" ] && alive && [ "$(date +%s)" -lt "$E" ]; do sleep 0.2 2>/dev/null || sleep 1; done
}
size() { echo $(( $(wc -c < "$1") )); }
kept() { if [ "$1" -lt "$M" ]; then echo "$1"; else echo "$M"; fi; }
last() { [ "$3" -eq 0 ] || tail -c "+$(($2 - $3 + 1))" "$1" | head -c "$3"; }
none() { cat > /dev/null; rm -rf "$D" 2>/dev/null; echo "hydrap0id nohome"; exit 0; }
no() { cat > /dev/null; echo "hydrap0id $1"; exit 0; }
ours() {
  [ -d "$D" ] || return 1
  [ -s "$D/pid" ] || [ -f "$D/exit" ] || return 1
  [ -z "$T" ] || [ ! -f "$D/tag" ] || [ "$(cat "$D/tag")" = "$T" ]
}
report() {
  C=-
  if [ ! -f "$D/exit" ] && alive; then S=running
  elif [ -f "$D/exit" ]; then S=done; C=$(cat "$D/exit")
  elif [ -f "$D/why" ]; then S=$(cat "$D/why")
  else S=${WHY:-lost}; fi
  C=${C:--}; S=${S:-${WHY:-lost}}
  O=$(size "$D/out"); Q=$(kept "$O"); R=$(size "$D/err"); U=$(kept "$R")
  echo "hydrap0id $S $C $O $Q $R $U"
  last "$D/out" "$O" "$Q"; last "$D/err" "$R" "$U"
}
case "$1" in
start)
  find "$J" -mindepth 1 -maxdepth 1 -type d -mtime +14 -exec rm -rf {} + 2>/dev/null
  if [ -f "$D/pid" ] || [ -f "$D/exit" ]; then
    if [ ! -f "$D/exit" ] && alive; then no taken; fi
    mv "$D" "$D.old.$(date +%s).$$" 2>/dev/null || no nohome
  fi
  mkdir -p "$D" || none
  cat > "$D/cmd" && true > "$D/out" && true > "$D/err" || none
  for X in timeout stopped output_limit; do echo "$X" > "$D/why.$X" || none; done
  echo "$T" > "$D/tag" || none
  boot > "$D/boot"
  cat > "$D/run" <<\HYDRAEND || none
D=$1; L=$2; MAX=$3
N=0
while [ ! -s "$D/pid" ]; do
  [ "$N" -lt 100 ] || exit 1
  sleep 0.1 2>/dev/null || sleep 1; N=$((N + 1))
done
end() {
  mv -f "$D/why.$1" "$D/why"
  kill -s TERM -- "-$$"; sudo -n kill -s TERM -- "-$$"
  sleep "$2"
  sudo -n kill -s KILL -- "-$$"; kill -s KILL -- "-$$"
}
cd "$HOME" 2>/dev/null
PATH="$PATH:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/opt/homebrew/bin:$HOME/.local/bin"
DEBIAN_FRONTEND=noninteractive; GIT_TERMINAL_PROMPT=0; PAGER=cat; GIT_PAGER=cat; SYSTEMD_PAGER=
export PATH DEBIAN_FRONTEND GIT_TERMINAL_PROMPT PAGER GIT_PAGER SYSTEMD_PAGER
(
  trap "" TERM
  sleep "$L" & echo $! > "$D/wd.t"; mv "$D/wd.t" "$D/wd"
  wait
  [ -f "$D/exit" ] && exit 0
  end timeout 5
) >/dev/null 2>&1 &
(
  trap "" TERM
  while [ -d "$D" ] && [ ! -f "$D/exit" ]; do
    [ -z "$(find "$D/out" "$D/err" -size "+${MAX}c")" ] || end output_limit 1
    sleep 1
  done
) >/dev/null 2>&1 &
while [ ! -f "$D/wd" ]; do sleep 0.1 2>/dev/null || sleep 1; done
X=$(command -v bash || echo sh)
"$X" "$D/cmd"
echo $? > "$D/exit.t"; mv "$D/exit.t" "$D/exit"
kill -s KILL "$(cat "$D/wd")" 2>/dev/null
HYDRAEND
  if command -v setsid >/dev/null 2>&1; then
    setsid sh "$D/run" "$D" "$L" "$6" </dev/null >"$D/out" 2>"$D/err" &
  else
    perl -e "use POSIX; POSIX::setsid(); exec @ARGV" sh "$D/run" "$D" "$L" "$6" </dev/null >"$D/out" 2>"$D/err" &
  fi
  echo $! > "$D/pid" || { kill -s KILL $!; none; }
  N=0
  while [ ! -f "$D/wd" ] && [ ! -f "$D/exit" ] && [ "$N" -lt 50 ]; do sleep 0.1 2>/dev/null || sleep 1; N=$((N + 1)); done
  hold "$W"; report ;;
check)
  ours || { echo "hydrap0id gone"; exit 0; }
  hold "$W"; report ;;
stop)
  ours || { echo "hydrap0id gone"; exit 0; }
  if [ ! -f "$D/exit" ] && alive; then
    WHY=stopped
    { mv -f "$D/why.stopped" "$D/why" || echo stopped > "$D/why"; } 2>/dev/null
    hit TERM; sleep 2; hit KILL; hold 2
  fi
  report ;;
esac
"#;

/// A device as the list has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    /// Its item id, `DV-3`: never reused, so it names the known-hosts file.
    pub id: String,
    pub name: String,
    /// Names and addresses, tried in order.
    pub addresses: Vec<String>,
    pub port: u16,
    pub login: String,
    /// Its public SSH identity as the setup line gave it. Empty: the first
    /// contact is remembered instead.
    pub host_keys: Vec<String>,
}

/// Is `s` a host name or address `ssh` can be given?
pub fn valid_address(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && s.starts_with(|c: char| c.is_ascii_alphanumeric() || c == ':')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '_'))
}

/// Is `s` a login name?
pub fn valid_login(s: &str) -> bool {
    s.len() <= 32
        && s.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-' | '.'))
}

/// How a job stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobState {
    Running,
    /// It ended by itself; the exit code says how.
    Done,
    /// It ran into its time limit and was ended.
    Timeout,
    /// It printed more than the device keeps and was ended; the end of its
    /// output is there.
    OutputLimit,
    /// Somebody stopped it.
    Stopped,
    /// It is gone without a result: the device restarted, or it was killed.
    Lost,
}

impl JobState {
    pub fn as_str(self) -> &'static str {
        match self {
            JobState::Running => "running",
            JobState::Done => "done",
            JobState::Timeout => "timeout",
            JobState::OutputLimit => "output_limit",
            JobState::Stopped => "stopped",
            JobState::Lost => "lost",
        }
    }
}

/// What a device said about a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobReport {
    pub state: JobState,
    pub exit: Option<i32>,
    /// The end of what it printed.
    pub stdout: String,
    pub stderr: String,
    /// How much it printed in all, in bytes.
    pub stdout_bytes: usize,
    pub stderr_bytes: usize,
    /// How much of that is in this report, in bytes.
    pub stdout_shown: usize,
    pub stderr_shown: usize,
    /// An unfinished last line of either output was left out.
    pub held_back: bool,
}

/// Why a device could not be reached or would not do it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// No address answered.
    Off,
    /// It answered, and did not let FlynnOS in.
    LoginRefused,
    /// Another machine answered, or the device was set up anew.
    NotTheSame,
    /// The connection broke; a command already sent keeps running.
    Broke,
    /// The job is not on the device.
    NoSuchJob,
    /// Nothing was started: too many calls at once, this box is not set up
    /// for it, or the device has no room to keep a job.
    NotNow,
}

/// A failure in plain words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failed {
    pub trouble: Trouble,
    pub message: String,
}

fn failed<T>(trouble: Trouble, message: impl Into<String>) -> Result<T, Failed> {
    Err(Failed {
        trouble,
        message: message.into(),
    })
}

/// What a failed start says when the script ran on the device and gave no
/// answer: it may have started the command, and it is no restart.
pub const START_FAILED: &str = "the start failed on the device";

/// Is it proven that `ssh` never got as far as running a command? A wrong
/// yes could run a command twice, so only what `ssh` says while connecting
/// or logging in counts.
fn never_connected(trouble: Trouble, stderr: &str) -> bool {
    match trouble {
        Trouble::Off => {
            stderr.contains("ssh: connect to host") || stderr.contains("ssh: Could not resolve")
        }
        Trouble::LoginRefused => {
            stderr.contains("Permission denied (")
                || stderr.contains("Too many authentication failures")
        }
        Trouble::NotTheSame | Trouble::NotNow => true,
        _ => false,
    }
}

/// What `ssh` gave back. The output stays bytes: the script counts bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Raw {
    pub status: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

/// The two things that touch the network; tests use a fake.
pub trait Carry: Send + Sync {
    /// Does something listen at `host`:`port`?
    fn answers(&self, host: &str, port: u16) -> bool;
    /// Run `ssh` with these arguments, feed it `stdin`, wait up to `timeout`.
    fn ssh(&self, args: &[String], stdin: &[u8], timeout: Duration) -> Result<Raw, String>;
}

/// The real thing.
pub struct SystemCarry;

/// A child that is killed and waited for however the call ends. Dropped
/// without that it stays a zombie, which counts against the service's task
/// limit until the service restarts (FT-2016).
struct Reaped(Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Asked before each thread is started: an error stands for the start's own,
/// so a test can be at the task limit.
type MayStart<'a> = &'a mut dyn FnMut() -> std::io::Result<()>;

/// A helper thread, or an error: `std::thread::spawn` panics when the task
/// limit is reached.
fn helper<T: Send + 'static>(
    start: MayStart,
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<std::thread::JoinHandle<T>, String> {
    start()
        .and_then(|()| std::thread::Builder::new().spawn(f))
        .map_err(|e| format!("cannot run ssh: {e}"))
}

fn drain(
    start: MayStart,
    mut r: impl Read + Send + 'static,
    max: usize,
) -> Result<std::thread::JoinHandle<Vec<u8>>, String> {
    helper(start, move || {
        let (mut out, mut buf) = (Vec::new(), [0u8; 8192]);
        while let Ok(n) = r.read(&mut buf) {
            if n == 0 {
                break;
            }
            let take = n.min(max - out.len());
            out.extend_from_slice(&buf[..take]);
        }
        out
    })
}

impl Carry for SystemCarry {
    fn answers(&self, host: &str, port: u16) -> bool {
        (host, port)
            .to_socket_addrs()
            .is_ok_and(|mut l| l.any(|a| std::net::TcpStream::connect_timeout(&a, CONNECT).is_ok()))
    }

    fn ssh(&self, args: &[String], stdin: &[u8], timeout: Duration) -> Result<Raw, String> {
        let ssh = crate::tools::tool_path("ssh")?;
        let child = Command::new(ssh)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot run ssh: {e}"))?;
        talk(child, stdin, timeout, &mut || Ok(()))
    }
}

/// Feed a started `ssh` and take its answer. Every way out reaps it.
fn talk(child: Child, stdin: &[u8], timeout: Duration, start: MayStart) -> Result<Raw, String> {
    let mut guard = Reaped(child);
    let child = &mut guard.0;
    let mut to = child.stdin.take().ok_or("no stdin")?;
    let bytes = stdin.to_vec();
    // its own thread: a device that does not read must not block us
    let feed = helper(start, move || {
        let _ = to.write_all(&bytes);
    })?;
    let out = drain(start, child.stdout.take().ok_or("no stdout")?, ANSWER_MAX)?;
    let err = drain(start, child.stderr.take().ok_or("no stderr")?, 64 * 1024)?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) => break s,
            None if Instant::now() >= deadline => {
                return Err("the device stopped answering".into());
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let _ = feed.join();
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    Ok(Raw {
        status: status.code().unwrap_or(-1),
        stdout,
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    })
}

/// What is known about a device without asking it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub up: bool,
    pub at_ms: i64,
    /// The address that answered.
    pub address: Option<String>,
}

/// How old a look may be and still say something about now (three rounds of
/// the service's two-minute look).
pub const STALE_LOOK_MS: i64 = 360_000;

/// How long a watched address that answered still counts as answering: longer
/// than the longest gap the Up list leaves between two checks.
const HEARD_MS: i64 = 960_000;

/// What is true of a device now (FT-1798): the one place it is decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// No recent look.
    Unknown,
    Up,
    /// The login does not answer, a watched address of it does: it is on.
    LoginSilent,
    /// Silent, not yet long enough to say more.
    Off,
    /// Silent since then: "down" for a device marked always on.
    Down(i64),
}

/// The last answer of one watched address of a device.
struct Heard {
    device: String,
    answering: bool,
    at_ms: Option<i64>,
}

/// Reaches devices. One per service.
pub struct Reach {
    /// `<data>/secrets/ssh`: the key and the known hosts.
    dir: PathBuf,
    carry: Arc<dyn Carry>,
    /// What the masker must hide from every result.
    secrets: Arc<dyn Credentials>,
    seen: Mutex<BTreeMap<String, Seen>>,
    /// When each device that does not answer now was first silent.
    silent: Mutex<BTreeMap<String, i64>>,
    /// The watched addresses that are a device's, by target id.
    heard: Mutex<BTreeMap<String, Heard>>,
    in_flight: Mutex<usize>,
    /// The waiting line for device commands (FT-2016).
    pub line: Arc<crate::line::Line>,
    /// The most bytes one output file of a job may hold.
    file_max: u64,
    /// Who works which screen, and the pictures their points belong to.
    pub screens: crate::screen::Screens,
}

struct Slot<'a>(&'a Mutex<usize>);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
    }
}

impl Reach {
    /// Open `dir`, making the key on the first start. The private key is
    /// written by `ssh-keygen` and only ever read by `ssh`.
    pub fn open(dir: &Path) -> Result<Reach, String> {
        crate::tools::check_tools()?;
        private_dir(dir)?;
        private_dir(&dir.join("known"))?;
        let key = dir.join("id");
        if !key.exists() {
            let keygen = crate::tools::tool_path("ssh-keygen")?;
            let out = Command::new(keygen)
                .args(["-q", "-t", "ed25519", "-N", "", "-C", "flynnos", "-f"])
                .arg(&key)
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("cannot run ssh-keygen: {e}"))?;
            if !out.status.success() {
                return Err(format!(
                    "ssh-keygen: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
        }
        Ok(Reach::with_carry(dir, Arc::new(SystemCarry)))
    }

    /// A reach over another carrier (tests).
    pub fn with_carry(dir: &Path, carry: Arc<dyn Carry>) -> Reach {
        Reach {
            dir: dir.to_owned(),
            carry,
            secrets: Arc::new(NoCredentials),
            seen: Mutex::default(),
            silent: Mutex::default(),
            heard: Mutex::default(),
            in_flight: Mutex::new(0),
            line: crate::line::Line::new(crate::line::AT_ONCE_DEFAULT),
            file_max: OUTPUT_FILE_MAX,
            screens: Default::default(),
        }
    }

    /// Hide these secret values from every result.
    pub fn with_secrets(mut self, secrets: Arc<dyn Credentials>) -> Reach {
        self.secrets = secrets;
        self
    }

    /// Send this many commands to one device at once (`[ssh] device_at_once`).
    pub fn with_at_once(mut self, at_once: usize) -> Reach {
        self.line = crate::line::Line::new(at_once);
        self
    }

    /// The masker for what the store holds right now.
    pub fn masker(&self) -> Masker {
        Masker::new(self.secrets.secret_values())
    }

    /// The public half of the key: what a device is told to trust.
    pub fn public_key(&self) -> Result<String, String> {
        std::fs::read_to_string(self.dir.join("id.pub"))
            .map(|s| s.trim().to_owned())
            .map_err(|e| format!("cannot read the public key: {e}"))
    }

    fn known_hosts(&self, id: &str) -> PathBuf {
        self.dir.join("known").join(id)
    }

    fn lock_seen(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Seen>> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What the last contact or look said.
    pub fn seen(&self, id: &str) -> Option<Seen> {
        self.lock_seen().get(id).cloned()
    }

    /// What a check of the watched address `target` found, and the listed
    /// device that address is (`None`: of no one device).
    pub fn heard(&self, target: &str, device: Option<&str>, answered: bool, now_ms: i64) {
        let mut heard = self.heard.lock().unwrap_or_else(|e| e.into_inner());
        let Some(device) = device else {
            heard.remove(target);
            return;
        };
        let last = heard
            .get(target)
            .filter(|h| h.device == device)
            .and_then(|h| h.at_ms);
        heard.insert(
            target.to_owned(),
            Heard {
                device: device.to_owned(),
                answering: answered,
                at_ms: if answered { Some(now_ms) } else { last },
            },
        );
    }

    /// Decide what a device is from the looks and the watched addresses. It
    /// is down only when the last look is recent and found no answer, no
    /// watched address of it answers now, and neither has for as long as the
    /// Up list waits before it raises ([`DEFAULT_ALERT_S`]), so one missed
    /// look or check says nothing.
    ///
    /// [`DEFAULT_ALERT_S`]: crate::health::DEFAULT_ALERT_S
    pub fn verdict(&self, id: &str, now_ms: i64) -> Verdict {
        let Some(seen) = self.seen(id).filter(|s| now_ms - s.at_ms <= STALE_LOOK_MS) else {
            return Verdict::Unknown;
        };
        if seen.up {
            return Verdict::Up;
        }
        let mut last = None;
        for h in self
            .heard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|h| h.device == id)
        {
            if h.answering && h.at_ms.is_some_and(|at| now_ms - at <= HEARD_MS) {
                return Verdict::LoginSilent;
            }
            last = last.max(h.at_ms);
        }
        let first = self
            .silent
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .copied();
        let Some(first) = first else {
            return Verdict::Off;
        };
        let since = first.max(last.unwrap_or(first));
        if seen.at_ms - since >= (crate::health::DEFAULT_ALERT_S * 1000) as i64 {
            Verdict::Down(since)
        } else {
            Verdict::Off
        }
    }

    /// When the silence of a device began, if it counts as down. Only meant
    /// for a device marked always on.
    pub fn down_since(&self, id: &str, now_ms: i64) -> Option<i64> {
        match self.verdict(id, now_ms) {
            Verdict::Down(since) => Some(since),
            _ => None,
        }
    }

    /// Write down the identity the setup line gave, when there is one. Only
    /// when it changed: a wiped device has a new identity.
    fn pin(&self, m: &Machine, alias: &str) -> Result<(), String> {
        if m.host_keys.is_empty() {
            return Ok(());
        }
        let pins: String = m
            .host_keys
            .iter()
            .map(|k| format!("{alias} {k}\n"))
            .collect();
        let file = self.known_hosts(alias);
        if std::fs::read_to_string(&file).ok().as_deref() == Some(&pins) {
            return Ok(());
        }
        write_whole(&file, &pins)
            .map_err(|e| format!("the identity of {} could not be kept: {e}", m.name))
    }

    /// The quoted `ssh` line that reaches a device, for a job on ARCADE
    /// itself; the command for the device goes behind it.
    pub fn line(&self, m: &Machine, now_ms: i64) -> Result<String, Failed> {
        let Some(address) = self.find(m, now_ms) else {
            return failed(
                Trouble::Off,
                format!(
                    "{} does not answer: it is off or not on the network",
                    m.name
                ),
            );
        };
        if let Err(e) = self.pin(m, &m.id) {
            return failed(Trouble::NotNow, e);
        }
        if !valid_login(&m.login) {
            return failed(
                Trouble::NotNow,
                format!("{} has no usable login name in the device list", m.name),
            );
        }
        // the job's ssh runs as root: a file root made, this service could
        // not read, and the device's identity would be lost to it
        let known = self.known_hosts(&m.id);
        if let Err(e) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&known)
        {
            return failed(
                Trouble::NotNow,
                format!("the identity of {} could not be kept: {e}", m.name),
            );
        }
        let mut a = self.args(m, &m.id, &address, String::new());
        a.pop();
        let words: Vec<String> = a.iter().map(|w| quoted(w)).collect();
        Ok(format!("ssh {}", words.join(" ")))
    }

    /// Find the address the device answers on now: the one that worked last,
    /// then its list in order.
    pub fn find(&self, m: &Machine, now_ms: i64) -> Option<String> {
        let last = self.seen(&m.id).and_then(|s| s.address);
        let mut tries: Vec<&String> = m.addresses.iter().collect();
        if let Some(l) = last
            .as_ref()
            .and_then(|l| m.addresses.iter().find(|a| *a == l))
        {
            tries.retain(|a| *a != l);
            tries.insert(0, l);
        }
        let hit = tries
            .into_iter()
            .filter(|a| valid_address(a))
            .find(|a| self.carry.answers(a, m.port))
            .cloned();
        {
            // a silence starts again after an answer, or after a gap with no look
            let going_on = self
                .seen(&m.id)
                .is_some_and(|s| !s.up && now_ms - s.at_ms <= STALE_LOOK_MS);
            let mut silent = self.silent.lock().unwrap_or_else(|e| e.into_inner());
            if hit.is_some() {
                silent.remove(&m.id);
            } else if !going_on {
                silent.insert(m.id.clone(), now_ms);
            }
        }
        self.lock_seen().insert(
            m.id.clone(),
            Seen {
                up: hit.is_some(),
                at_ms: now_ms,
                address: hit.clone().or(last),
            },
        );
        hit
    }

    /// Look which of these devices answer, all at once. `true`: a thread
    /// could not be started, so some were looked at one by one.
    pub fn look(&self, list: &[Machine], now_ms: i64) -> bool {
        self.look_with(list, now_ms, &mut || Ok(()))
    }

    fn look_with(&self, list: &[Machine], now_ms: i64, start: MayStart) -> bool {
        let mut fell_back = false;
        std::thread::scope(|s| {
            for m in list {
                // `s.spawn` panics at the task limit, which would end the
                // caller's watch for good: then look here, one by one
                let own = start().and_then(|()| {
                    std::thread::Builder::new().spawn_scoped(s, move || {
                        self.find(m, now_ms);
                    })
                });
                if own.is_err() {
                    fell_back = true;
                    self.find(m, now_ms);
                }
            }
        });
        fell_back
    }

    fn args(&self, m: &Machine, alias: &str, address: &str, command: String) -> Vec<String> {
        let mut a: Vec<String> = ["-F", "/dev/null", "-T"].map(String::from).into();
        for o in [
            "BatchMode=yes".to_owned(),
            "LogLevel=ERROR".into(),
            "IdentitiesOnly=yes".into(),
            "IdentityAgent=none".into(),
            "PreferredAuthentications=publickey".into(),
            format!(
                "StrictHostKeyChecking={}",
                if m.host_keys.is_empty() {
                    "accept-new"
                } else {
                    "yes"
                }
            ),
            "UpdateHostKeys=no".into(),
            // the identity belongs to the device, whatever address it has now
            format!("HostKeyAlias={alias}"),
            format!("UserKnownHostsFile={}", self.known_hosts(alias).display()),
            "GlobalKnownHostsFile=/dev/null".into(),
            "ConnectTimeout=5".into(),
            "ServerAliveInterval=5".into(),
            "ServerAliveCountMax=3".into(),
            "ForwardAgent=no".into(),
            "ForwardX11=no".into(),
            "ClearAllForwardings=yes".into(),
        ] {
            a.extend(["-o".to_owned(), o]);
        }
        a.extend([
            "-i".into(),
            self.dir.join("id").display().to_string(),
            "-p".into(),
            m.port.to_string(),
            "-l".into(),
            m.login.clone(),
            "--".into(),
            address.to_owned(),
            command,
        ]);
        a
    }

    /// Run `command` on the device and give back what came.
    fn send(
        &self,
        m: &Machine,
        alias: &str,
        now_ms: i64,
        command: String,
        stdin: &[u8],
        timeout: Duration,
        capped: bool,
    ) -> Result<Raw, Failed> {
        let _slot = {
            let mut n = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            if capped && *n >= IN_FLIGHT_MAX {
                return failed(
                    Trouble::NotNow,
                    format!(
                        "{IN_FLIGHT_MAX} device calls are running already; try again in a moment"
                    ),
                );
            }
            *n += 1;
            Slot(&self.in_flight)
        };
        if !valid_login(&m.login) {
            return failed(
                Trouble::NotNow,
                format!("{} has no usable login name in the device list", m.name),
            );
        }
        let Some(address) = self.find(m, now_ms) else {
            return failed(
                Trouble::Off,
                format!(
                    "{} is off or not on the network: nothing answered at {} (port {})",
                    m.name,
                    m.addresses.join(", "),
                    m.port
                ),
            );
        };
        if let Err(e) = self.pin(m, alias) {
            return failed(Trouble::NotNow, e);
        }
        self.carry
            .ssh(&self.args(m, alias, &address, command), stdin, timeout)
            .map_err(|e| Failed {
                trouble: Trouble::Broke,
                message: format!("the connection to {} broke: {e}", m.name),
            })
    }

    /// What `ssh` said when the answer is not there, with nothing secret.
    fn said(&self, m: &Machine, out: &Raw) -> Failed {
        let mut f = explain(m, out);
        // ssh may name the key's path, the device may print anything
        let dir = self.dir.display().to_string();
        f.message = self.masker().text(&f.message.replace(&dir, "<key store>"));
        f
    }

    /// Run a Python `program` as root on the device, with `input` on its
    /// stdin, and give back the bytes it answers. It is no job: the program
    /// travels with the call, and neither it nor its input or answer is
    /// written down on the device. The answer is not masked.
    pub fn ask(
        &self,
        m: &Machine,
        now_ms: i64,
        program: &str,
        input: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, Failed> {
        let out = self.send(
            m,
            &m.id,
            now_ms,
            format!(
                "sudo -n python3 -I -c 'import sys; exec(sys.stdin.buffer.read(int(sys.argv[1])))' {}",
                program.len()
            ),
            &[program.as_bytes(), input].concat(),
            timeout,
            true,
        )?;
        if out.status == 0 {
            Ok(out.stdout)
        } else {
            Err(self.said(m, &out))
        }
    }

    /// Run `command` on the device as its login, with `input` on its stdin
    /// (FT-2027). It is no job. The device must show one of `m.host_keys`:
    /// they are written down apart from what other calls remember of it, and
    /// a machine with none is not contacted. `Ok` is what the command itself
    /// came to; `ssh`'s own failures are `Err`, and [`Trouble::Broke`] means
    /// the command may have run.
    pub fn feed(
        &self,
        m: &Machine,
        now_ms: i64,
        command: String,
        input: &[u8],
        timeout: Duration,
    ) -> Result<Raw, Failed> {
        if m.host_keys.is_empty() {
            return failed(
                Trouble::NotNow,
                format!("{} has no identity to check it by", m.name),
            );
        }
        let alias = format!("{}-inbox", m.id);
        let out = self.send(m, &alias, now_ms, command, input, timeout, true)?;
        // 255 is ssh's own, and -1 an ssh that was killed
        if out.status == 255 || out.status < 0 {
            return Err(self.said(m, &out));
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn call(
        &self,
        m: &Machine,
        now_ms: i64,
        verb: &[String],
        stamp: &str,
        stdin: &[u8],
        wait_s: u32,
        bytes: usize,
    ) -> Result<JobReport, Failed> {
        let out = self.send(
            m,
            &m.id,
            now_ms,
            format!("sh -c 'T={stamp}\n{SCRIPT}' hydrap0id {}", verb.join(" ")),
            stdin,
            Duration::from_secs(u64::from(wait_s) + 8),
            // a check or a stop always gets through: looks have their own
            // limit ([`crate::line`]), and a stop must never be refused
            verb[0] == "start",
        )?;
        match parse(&out.stdout) {
            Some(Ok(mut r)) => {
                let hide = self.masker();
                let want = bytes.min(OUTPUT_MAX);
                let (out_held, err_held);
                (r.stdout, r.stdout_shown, out_held) = to_show(
                    &hide,
                    &r.stdout,
                    r.stdout_bytes,
                    r.stdout_shown,
                    want,
                    r.state,
                );
                (r.stderr, r.stderr_shown, err_held) = to_show(
                    &hide,
                    &r.stderr,
                    r.stderr_bytes,
                    r.stderr_shown,
                    want,
                    r.state,
                );
                r.held_back = out_held || err_held;
                Ok(r)
            }
            Some(Err(w)) if w == "gone" => failed(
                Trouble::NoSuchJob,
                format!(
                    "{} no longer has this job (they are kept 14 days, and a wipe removes them)",
                    m.name
                ),
            ),
            Some(Err(w)) if w == "nohome" => failed(
                Trouble::NotNow,
                format!(
                    "{} has no place to keep the job, so nothing was started: its disk may be full or read-only",
                    m.name
                ),
            ),
            Some(Err(w)) if w == "taken" => failed(
                Trouble::NotNow,
                format!(
                    "{} still runs an older job with this number (from before a ledger restore), so nothing was started: run the command again, it gets the next number",
                    m.name
                ),
            ),
            Some(Err(_)) => failed(
                Trouble::Broke,
                format!("{} gave an answer FlynnOS does not know", m.name),
            ),
            None => {
                let mut f = self.said(m, &out);
                if verb[0] == "start" {
                    // ssh ends with 255 for its own failures; any other code
                    // is the device's, so the script ran there
                    if out.status != 255 {
                        f.trouble = Trouble::Broke;
                        f.message = format!("{START_FAILED}: {}", f.message);
                    } else if !never_connected(f.trouble, &out.stderr) {
                        f.trouble = Trouble::Broke;
                    }
                }
                Err(f)
            }
        }
    }

    /// Start `command` as job `job` and wait up to `wait_s` for it. A job is
    /// `J-41`, or `J-41@<ms>` with the time the ledger wrote it down, which
    /// tells it from another job with the same number (FT-1613).
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &self,
        m: &Machine,
        now_ms: i64,
        job: &str,
        command: &str,
        wait_s: u32,
        limit_s: u32,
        bytes: usize,
    ) -> Result<JobReport, Failed> {
        let wait = wait_s.min(WAIT_MAX_S);
        let (job, stamp) = stamped(job);
        let mut words = verb("start", job, wait, limit_s, bytes);
        words.push(self.file_max.to_string());
        self.call(m, now_ms, &words, stamp, command.as_bytes(), wait, bytes)
    }

    /// How job `job` stands, after waiting up to `wait_s` for its end.
    pub fn check(
        &self,
        m: &Machine,
        now_ms: i64,
        job: &str,
        wait_s: u32,
        bytes: usize,
    ) -> Result<JobReport, Failed> {
        let wait = wait_s.min(WAIT_MAX_S);
        let (job, stamp) = stamped(job);
        let words = verb("check", job, wait, 0, bytes);
        self.call(m, now_ms, &words, stamp, b"", wait, bytes)
    }

    /// End job `job` and everything it started.
    pub fn stop(
        &self,
        m: &Machine,
        now_ms: i64,
        job: &str,
        bytes: usize,
    ) -> Result<JobReport, Failed> {
        let (job, stamp) = stamped(job);
        let words = verb("stop", job, 0, 0, bytes);
        self.call(m, now_ms, &words, stamp, b"", 10, bytes)
    }
}

/// One word for a shell, whatever is in it.
pub fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `J-41@123` to its number and stamp. Anything but digits after the `@` is
/// no stamp: it goes into the script as it is.
fn stamped(job: &str) -> (&str, &str) {
    let (id, stamp) = job.split_once('@').unwrap_or((job, ""));
    let digits = stamp.bytes().all(|b| b.is_ascii_digit());
    (id, if digits { stamp } else { "" })
}

fn verb(v: &str, job: &str, wait: u32, limit: u32, bytes: usize) -> Vec<String> {
    debug_assert!(job.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    vec![
        v.into(),
        job.into(),
        wait.to_string(),
        limit.to_string(),
        (bytes.min(OUTPUT_MAX) + LOOK_BACK).to_string(),
    ]
}

/// What a report shows of one output, and how many bytes that is. `sent` of
/// its `total` bytes came as `raw`; the last `want` are shown. Everything is
/// masked first and cut after, and nothing next to a cut is trusted: what
/// may be the rest of a secret goes (FT-1608). Only a job that is `Done`
/// printed its last word whole. In any other state (running, or ended by a
/// stop, a time limit, ...) a line not finished is held back: no detector
/// knows half a token (FT-1717).
fn to_show(
    hide: &Masker,
    raw: &str,
    total: usize,
    sent: usize,
    want: usize,
    state: JobState,
) -> (String, usize, bool) {
    let mut text = if total > sent {
        hide.text_cut_at_start(raw, LOOK_BACK)
    } else {
        hide.text(raw)
    };
    let mut held = false;
    if state != JobState::Done {
        let whole = text.len();
        text = hide.trim_partial_tail(&text);
        // `\r` ends a line too: progress output redraws with it
        text.truncate(text.rfind(['\n', '\r']).map_or(0, |i| i + 1));
        held = text.len() < whole;
    }
    if total <= want {
        return (text, sent, held);
    }
    let mut at = text.len().saturating_sub(want);
    while !text.is_char_boundary(at) {
        at += 1;
    }
    // a mask is shown whole or not at all, and never more than `want`
    if let Some(back) =
        (1..MASK.len().min(at + 1)).find(|b| text.as_bytes()[at - b..].starts_with(MASK.as_bytes()))
    {
        at += MASK.len() - back;
    }
    let text = text.split_off(at);
    let n = text.len();
    (text, n, held)
}

/// Never half there: another call may be reading it.
fn write_whole(file: &Path, text: &str) -> std::io::Result<()> {
    let new = file.with_extension("new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, file)
}

fn private_dir(p: &Path) -> Result<(), String> {
    std::fs::create_dir_all(p).map_err(|e| format!("cannot make {}: {e}", p.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("cannot protect {}: {e}", p.display()))?;
    }
    Ok(())
}

/// The answer of the script: the line it starts with, then both outputs. A
/// login banner may come before it. `None`: the script never answered.
fn parse(out: &[u8]) -> Option<Result<JobReport, String>> {
    let head: &[u8] = b"hydrap0id ";
    let at = if out.starts_with(head) {
        0
    } else {
        let find = [b"\n", head].concat();
        out.windows(find.len()).position(|w| w == find)? + 1
    };
    let end = at + out[at..].iter().position(|b| *b == b'\n')?;
    let (line, rest) = (std::str::from_utf8(&out[at..end]).ok()?, &out[end + 1..]);
    let w: Vec<&str> = line.split(' ').collect();
    let [_, state, exit, total_out, shown_out, total_err, shown_err] = w[..] else {
        return Some(Err(w.get(1).copied().unwrap_or("").to_owned()));
    };
    let state = match state {
        "running" => JobState::Running,
        "done" => JobState::Done,
        "timeout" => JobState::Timeout,
        "output_limit" => JobState::OutputLimit,
        "stopped" => JobState::Stopped,
        _ => JobState::Lost,
    };
    let n = |s: &str| s.parse::<usize>().unwrap_or(0);
    let (o, e) = rest.split_at(n(shown_out).min(rest.len()));
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    Some(Ok(JobReport {
        state,
        exit: exit.parse().ok(),
        stdout: text(o),
        stderr: text(e),
        stdout_bytes: n(total_out),
        stderr_bytes: n(total_err),
        stdout_shown: n(shown_out),
        stderr_shown: n(shown_err),
        held_back: false,
    }))
}

/// What `ssh` said, in plain words.
fn explain(m: &Machine, out: &Raw) -> Failed {
    let e = &out.stderr;
    let has = |l: &[&str]| l.iter().any(|s| e.contains(s));
    let (trouble, message) = if has(&["Host key verification failed", "IDENTIFICATION HAS CHANGED"])
    {
        (
            Trouble::NotTheSame,
            format!(
                "{} does not have the identity FlynnOS remembers: it was set up anew, or another machine has its address. If Flynn wiped it, run the setup line on it again",
                m.name
            ),
        )
    } else if has(&[
        "kex_exchange_identification",
        "ssh_exchange_identification",
        "during banner exchange",
    ]) {
        // ended before the key exchange: no command went over it
        (
            Trouble::NotNow,
            format!(
                "the connection to {} ended before it began, so nothing was sent; try again",
                m.name
            ),
        )
    } else if has(&[
        "ssh_dispatch_run_fatal",
        "Read from remote host",
        "closed by remote host",
        "client_loop:",
        "packet_write_wait",
    ]) {
        // the session may have been up: whatever was sent may run
        (
            Trouble::Broke,
            format!("the connection to {} was closed or broke", m.name),
        )
    } else if has(&["Permission denied", "Too many authentication failures"]) {
        (
            Trouble::LoginRefused,
            format!(
                "{} is on but did not let FlynnOS in as {}: run the setup line on it",
                m.name, m.login
            ),
        )
    } else if has(&[
        "timed out",
        "refused",
        "No route",
        "Could not resolve",
        "unreachable",
    ]) {
        (
            Trouble::Off,
            format!("{} is off or not on the network", m.name),
        )
    } else {
        let last = e.lines().last().unwrap_or("").chars().take(200);
        (
            Trouble::Broke,
            format!(
                "{} did not answer as expected (ssh ended with {}): {}",
                m.name,
                out.status,
                last.collect::<String>()
            ),
        )
    };
    Failed { trouble, message }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine() -> Machine {
        Machine {
            id: "DV-3".into(),
            name: "bench".into(),
            addresses: vec!["bench.example".into(), "bench-old.example".into()],
            port: 22,
            login: "claude".into(),
            host_keys: vec![],
        }
    }

    /// Runs the real script with the local `sh`, as a device would.
    struct Here {
        home: PathBuf,
        /// Answer for `sysctl` as a Mac whose clock is corrected all the time.
        mac: bool,
    }

    /// The boot time moves with every look, the boot session does not.
    const MAC_SYSCTL: &str = r#"sysctl() {
  echo x >> "$HOME/looks"
  case "$2" in
  kern.boottime) echo "{ sec = $(($(wc -l < "$HOME/looks"))), usec = 0 } Thu Jan 1" ;;
  kern.bootsessionuuid) echo 00000000-0000-4000-8000-000000000001 ;;
  esac
}
boot() {"#;

    impl Carry for Here {
        fn answers(&self, host: &str, _: u16) -> bool {
            host == "bench-old.example"
        }
        fn ssh(&self, args: &[String], stdin: &[u8], _: Duration) -> Result<Raw, String> {
            let mut line = args.last().unwrap().clone();
            if self.mac {
                line = line
                    .replace("/proc/sys/kernel/random/boot_id", "/nowhere/boot_id")
                    .replacen("boot() {", MAC_SYSCTL, 1);
            }
            let mut c = Command::new("sh")
                .arg("-c")
                .arg(line)
                .env("HOME", &self.home)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            c.stdin.take().unwrap().write_all(stdin).unwrap();
            let o = c.wait_with_output().unwrap();
            Ok(Raw {
                status: o.status.code().unwrap_or(-1),
                stdout: o.stdout,
                stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
            })
        }
    }

    fn here(name: &str) -> Reach {
        here_as(name, false)
    }

    fn here_as(name: &str, mac: bool) -> Reach {
        let home = std::env::temp_dir().join(format!("hydrap0id-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        Reach::with_carry(
            &home,
            Arc::new(Here {
                home: home.clone(),
                mac,
            }),
        )
    }

    #[test]
    fn the_script_fits_in_one_pair_of_single_quotes() {
        assert!(!SCRIPT.contains('\''));
    }

    #[test]
    fn a_quick_command_answers_with_both_outputs_and_its_code() {
        let r = here("quick");
        let cmd = "echo \"it's $((40+2))\"; echo 'oh no' >&2; exit 3";
        let o = r
            .start(&machine(), 0, "J-1", cmd, 20, 60, OUTPUT_DEFAULT)
            .unwrap();
        assert_eq!((o.state, o.exit), (JobState::Done, Some(3)));
        assert_eq!(
            (o.stdout.as_str(), o.stderr.as_str()),
            ("it's 42\n", "oh no\n")
        );
        // the second address answered, and that is remembered
        let s = r.seen("DV-3").unwrap();
        assert!(s.up && s.address.as_deref() == Some("bench-old.example"));
    }

    #[test]
    fn a_command_that_asks_gets_no_answer_and_does_not_hang() {
        let r = here("asks");
        let o = r
            .start(&machine(), 0, "J-1", "read x; echo \"[$x]\"", 20, 60, 1000)
            .unwrap();
        assert_eq!((o.state, o.stdout.as_str()), (JobState::Done, "[]\n"));
    }

    #[test]
    fn long_output_keeps_its_end_and_says_how_much_there_was() {
        let r = here("long");
        let o = r
            .start(&machine(), 0, "J-1", "seq 1 5000", 20, 60, 100)
            .unwrap();
        assert_eq!((o.stdout_shown, o.stdout.len()), (100, 100));
        assert!(o.stdout_bytes > 20_000 && o.stdout.ends_with("5000\n"));
    }

    #[test]
    fn a_slow_command_goes_on_and_can_be_checked_and_stopped() {
        let r = here("slow");
        let m = machine();
        let o = r
            .start(&m, 0, "J-1", "echo hi; sleep 100", 1, 600, 1000)
            .unwrap();
        assert_eq!((o.state, o.exit), (JobState::Running, None));
        assert_eq!(o.stdout, "hi\n");
        assert_eq!(
            r.check(&m, 0, "J-1", 0, 1000).unwrap().state,
            JobState::Running
        );
        assert_eq!(r.stop(&m, 0, "J-1", 1000).unwrap().state, JobState::Stopped);
        assert_eq!(
            r.check(&m, 0, "J-1", 0, 1000).unwrap().state,
            JobState::Stopped
        );
        let e = r.check(&m, 0, "J-9", 0, 1000).unwrap_err();
        assert_eq!(e.trouble, Trouble::NoSuchJob);
    }

    #[test]
    fn the_time_limit_is_kept_on_the_device() {
        let r = here("limit");
        let o = r
            .start(&machine(), 0, "J-1", "sleep 100", 20, 1, 1000)
            .unwrap();
        assert_eq!(o.state, JobState::Timeout);
    }

    #[test]
    fn output_that_is_not_text_stays_on_its_own_side() {
        let j = parse(b"banner\nhydrap0id done 0 3 3 2 2\n\xff\xfe\nok").unwrap();
        let j = j.unwrap();
        assert_eq!(j.stderr, "ok");
        assert!(j.stdout.ends_with('\n'));
    }

    #[test]
    fn a_process_that_is_not_the_job_is_never_stopped() {
        let r = here("reused");
        let m = machine();
        r.start(&m, 0, "J-1", "sleep 100", 0, 600, 10).unwrap();
        // the number now belongs to another process: this test itself
        let dir = r.dir.join(".hydrap0id/jobs/J-1");
        let pid = std::fs::read_to_string(dir.join("pid")).unwrap();
        std::fs::write(dir.join("pid"), std::process::id().to_string()).unwrap();
        assert_eq!(r.stop(&m, 0, "J-1", 10).unwrap().state, JobState::Lost);
        std::fs::write(dir.join("pid"), pid).unwrap();
        assert_eq!(r.stop(&m, 0, "J-1", 10).unwrap().state, JobState::Stopped);
    }

    #[test]
    fn a_corrected_clock_on_a_mac_does_not_lose_a_running_job() {
        let r = here_as("clock", true);
        let m = machine();
        let o = r.start(&m, 0, "J-1", "sleep 100", 0, 600, 10).unwrap();
        assert_eq!(o.state, JobState::Running);
        assert_eq!(
            r.check(&m, 0, "J-1", 0, 10).unwrap().state,
            JobState::Running
        );
        assert_eq!(r.stop(&m, 0, "J-1", 10).unwrap().state, JobState::Stopped);
    }

    #[test]
    fn a_job_that_holds_only_the_old_boot_time_can_still_be_checked_and_stopped() {
        let r = here_as("oldboot", true);
        let m = machine();
        r.start(&m, 0, "J-1", "sleep 100", 0, 600, 10).unwrap();
        let boot = r.dir.join(".hydrap0id/jobs/J-1/boot");
        std::fs::write(&boot, "{ sec = 7, usec = 0 } Thu Jan 1\n").unwrap();
        assert_eq!(
            r.check(&m, 0, "J-1", 0, 10).unwrap().state,
            JobState::Running
        );
        // another boot session is a restart, whatever runs now
        std::fs::write(&boot, "00000000-0000-4000-8000-000000000002\n").unwrap();
        assert_eq!(r.check(&m, 0, "J-1", 0, 10).unwrap().state, JobState::Lost);
        std::fs::write(&boot, "").unwrap();
        assert_eq!(r.stop(&m, 0, "J-1", 10).unwrap().state, JobState::Stopped);
    }

    #[test]
    fn a_job_the_device_has_no_room_for_is_not_started_and_says_so() {
        let m = machine();
        // the jobs folder cannot be made
        let r = here("nohome");
        std::fs::write(r.dir.join(".hydrap0id"), "in the way").unwrap();
        let e = r
            .start(&m, 0, "J-1", "echo x > \"$HOME/ran\"", 5, 60, 10)
            .unwrap_err();
        assert_eq!(e.trouble, Trouble::NotNow, "{}", e.message);
        assert!(e.message.contains("nothing was started"), "{}", e.message);
        assert!(!r.dir.join("ran").exists());
        // the folder is there, but the command cannot be written into it
        let r = here("nocmd");
        std::fs::create_dir_all(r.dir.join(".hydrap0id/jobs/J-1/cmd")).unwrap();
        let e = r
            .start(&m, 0, "J-1", "echo x > \"$HOME/ran\"", 5, 60, 10)
            .unwrap_err();
        assert_eq!(e.trouble, Trouble::NotNow, "{}", e.message);
        assert!(!r.dir.join("ran").exists());
    }

    #[test]
    fn a_job_number_that_comes_round_again_never_shows_the_other_jobs_result() {
        let r = here("again");
        let m = machine();
        let go = |job: &str, cmd: &str, wait| r.start(&m, 0, job, cmd, wait, 60, 1000).unwrap();
        let o = go("J-1@100", "echo first; exit 3", 20);
        assert_eq!((o.state, o.exit), (JobState::Done, Some(3)));
        // the ledger was restored: the same number, another job
        let o = go("J-1@200", "sleep 1; echo second", 20);
        assert_eq!(
            (o.state, o.exit, o.stdout.as_str()),
            (JobState::Done, Some(0), "second\n")
        );
        // the first job's folder is kept, beside the new one
        let kept = std::fs::read_dir(r.dir.join(".hydrap0id/jobs"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.to_string_lossy().contains("J-1.old."))
            .unwrap();
        assert_eq!(std::fs::read(kept.join("out")).unwrap(), b"first\n");
        // a job that never reached the device does not get this one's result
        for e in [
            r.check(&m, 0, "J-1@300", 0, 10).unwrap_err(),
            r.stop(&m, 0, "J-1@300", 10).unwrap_err(),
        ] {
            assert_eq!(e.trouble, Trouble::NoSuchJob, "{}", e.message);
        }
        // a folder from before the stamp is still readable
        std::fs::remove_file(r.dir.join(".hydrap0id/jobs/J-1/tag")).unwrap();
        let o = r.check(&m, 0, "J-1@300", 0, 1000).unwrap();
        assert_eq!(o.stdout, "second\n");
    }

    #[test]
    fn a_job_number_still_running_from_before_is_left_alone() {
        let r = here("running");
        let m = machine();
        r.start(&m, 0, "J-1@100", "sleep 100", 0, 600, 10).unwrap();
        let e = r
            .start(&m, 0, "J-1@200", "echo x > \"$HOME/ran\"", 5, 60, 10)
            .unwrap_err();
        assert_eq!(e.trouble, Trouble::NotNow, "{}", e.message);
        assert!(e.message.contains("nothing was started"), "{}", e.message);
        assert!(!r.dir.join("ran").exists());
        assert_eq!(
            r.stop(&m, 0, "J-1@100", 10).unwrap().state,
            JobState::Stopped
        );
    }

    #[test]
    fn a_job_that_prints_too_much_is_ended_and_keeps_the_end_of_its_output() {
        let mut r = here("flood");
        r.file_max = 50_000;
        let m = machine();
        let cmd = "i=0; while :; do i=$((i+1)); echo \"line $i\"; done";
        let o = r.start(&m, 0, "J-1", cmd, 30, 600, 1000).unwrap();
        assert_eq!((o.state, o.exit), (JobState::OutputLimit, None));
        let o = r.check(&m, 0, "J-1", 0, 1000).unwrap();
        assert_eq!(o.state, JobState::OutputLimit);
        assert!(o.stdout_bytes > 50_000 && o.stdout_shown == 1000);
        let all = std::fs::read_to_string(r.dir.join(".hydrap0id/jobs/J-1/out")).unwrap();
        assert!(all.ends_with(&o.stdout) && !o.stdout.is_empty());
    }

    #[test]
    fn a_job_can_be_checked_and_stopped_when_the_device_cannot_write() {
        use std::os::unix::fs::PermissionsExt;
        let r = here("full");
        let m = machine();
        r.start(&m, 0, "J-1", "echo hi; sleep 100", 1, 600, 100)
            .unwrap();
        let dir = r.dir.join(".hydrap0id/jobs/J-1");
        let mode = |n| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(n)).unwrap();
        mode(0o500);
        let seen = r.check(&m, 0, "J-1", 0, 100);
        let ended = r.stop(&m, 0, "J-1", 100);
        mode(0o700);
        let (seen, ended) = (seen.unwrap(), ended.unwrap());
        assert_eq!(
            (seen.state, seen.stdout.as_str()),
            (JobState::Running, "hi\n")
        );
        assert_eq!(
            (ended.state, ended.stdout.as_str()),
            (JobState::Stopped, "hi\n")
        );
    }

    /// A made-up value a store could hold.
    const SECRET: &str = "swordfish-0123456789";

    struct Holds;

    impl Credentials for Holds {
        fn has(&self, _: &str) -> bool {
            false
        }
        fn get(&self, _: &str) -> Option<crate::plugin::Secret> {
            None
        }
        fn secret_values(&self) -> Vec<String> {
            vec![SECRET.to_owned()]
        }
    }

    #[test]
    fn a_secret_the_cut_falls_into_is_masked_on_a_device() {
        let r = here("cutsecret").with_secrets(Arc::new(Holds));
        // far more than one answer carries, and the cut is inside the value
        let cmd = format!("seq 1 9000; printf 'pw={SECRET} end\\n'");
        let o = r.start(&machine(), 0, "J-1", &cmd, 20, 60, 13).unwrap();
        assert_eq!(o.state, JobState::Done);
        assert_eq!(o.stdout, "[masked] end\n");
        assert!(o.stdout_bytes > o.stdout_shown);
    }

    /// What `to_show` makes of `out` when `want` bytes are asked for and
    /// the device sends `sent` at most.
    fn shows(out: &str, want: usize, sent: usize, ended: bool) -> String {
        let hide = Masker::new([SECRET.to_owned()]);
        let raw = &out[out.len().saturating_sub(sent)..];
        let state = if ended {
            JobState::Done
        } else {
            JobState::Running
        };
        to_show(&hide, raw, out.len(), raw.len(), want, state).0
    }

    #[test]
    fn no_cut_at_any_byte_shows_a_part_of_a_secret() {
        let key = format!(
            "-----BEGIN {k}-----\nQUJDREVG\nR0hJSktM\n-----END {k}-----",
            k = "OPENSSH PRIVATE KEY"
        );
        let bearer = "Authorization: Bearer tuvw0123tuvw0123";
        let out = format!("one\npw={SECRET} two\n{key}\n{bearer}\nthe end\n");
        let parts = [
            "fish", "sword", "456", "789", "QUJD", "SktM", "0123", "tuvw",
        ];
        for want in 0..=out.len() {
            // the look back reaches the start, or only a little further
            for sent in [out.len(), want, want + 5] {
                let s = shows(&out, want, sent, true);
                assert!(s.len() <= want, "want {want}, sent {sent}: {s:?}");
                for p in parts {
                    assert!(!s.contains(p), "want {want}, sent {sent}: {s:?}");
                }
                assert!(
                    want < 8 || sent == want || s.ends_with("the end\n"),
                    "{s:?}"
                );
            }
        }
    }

    #[test]
    fn a_secret_still_being_printed_is_not_shown_in_part() {
        let half = format!("login\npw={}", &SECRET[..12]);
        assert_eq!(shows(&half, 100, 100, false), "login\n");
        assert_eq!(shows("all\nof it\n", 100, 100, false), "all\nof it\n");
    }

    /// FT-1717: half a token is no stored value and no detector knows it.
    #[test]
    fn a_running_job_shows_no_line_that_is_not_finished() {
        let r = here("halfline");
        let m = machine();
        let half = "printf 'one\\nAuthorization: Bearer tuvw0123'; printf 'ghp_tuvw' >&2";
        let cmd = format!("{half}; sleep 100");
        let o = r.start(&m, 0, "J-1", &cmd, 2, 600, 1000).unwrap();
        assert_eq!(o.state, JobState::Running);
        assert_eq!((o.stdout.as_str(), o.stderr.as_str()), ("one\n", ""));
        assert_eq!(r.stop(&m, 0, "J-1", 1000).unwrap().state, JobState::Stopped);
    }

    /// FT-1717: on a full disk the exit and reason files can be empty.
    #[test]
    fn an_empty_exit_or_reason_file_still_gives_a_report() {
        let r = here("emptyexit");
        let m = machine();
        r.start(&m, 0, "J-1", "echo hi", 20, 60, 100).unwrap();
        let dir = r.dir.join(".hydrap0id/jobs/J-1");
        std::fs::write(dir.join("exit"), "").unwrap();
        let o = r.check(&m, 0, "J-1", 0, 100).unwrap();
        assert_eq!((o.state, o.exit), (JobState::Done, None));
        assert_eq!(o.stdout, "hi\n");
        std::fs::remove_file(dir.join("exit")).unwrap();
        std::fs::write(dir.join("why"), "").unwrap();
        let o = r.check(&m, 0, "J-1", 0, 100).unwrap();
        assert_eq!((o.state, o.exit), (JobState::Lost, None));
    }

    /// FT-1717: a job that was cut off can leave half a token as its last line.
    #[test]
    fn an_ended_job_that_is_not_done_shows_no_unfinished_line() {
        use JobState::{Lost, OutputLimit, Stopped, Timeout};
        let hide = Masker::new([SECRET.to_owned()]);
        let show = |raw: &str, state| to_show(&hide, raw, raw.len(), raw.len(), 100, state).0;
        for state in [Stopped, Timeout, OutputLimit, Lost] {
            for half in ["Authorization: Bearer tuvw0123", "ghp_tuvw"] {
                assert_eq!(show(&format!("one\n{half}"), state), "one\n", "{state:?}");
            }
            assert_eq!(show("one\nall done\n", state), "one\nall done\n");
        }
    }

    #[test]
    fn one_very_long_line_keeps_its_end() {
        let out = format!("{}THE-END", "ab ".repeat(20_000));
        let s = shows(&out, 50, 50 + LOOK_BACK, true);
        assert!(s.len() == 50 && s.ends_with("ab THE-END"), "{s}");
        let out = format!("{}THE-END", "a".repeat(60_000));
        let s = shows(&out, 50, 50 + LOOK_BACK, true);
        assert!(s.len() == 50 && s.ends_with("aaTHE-END"), "{s}");
    }

    /// FT-1798: one missed look is not down, five minutes of silence is, an
    /// old look or none says nothing, and an answer ends it.
    #[test]
    fn down_needs_a_recent_look_and_five_minutes_of_silence() {
        struct Flip(std::sync::Arc<std::sync::atomic::AtomicBool>);
        impl Carry for Flip {
            fn answers(&self, _: &str, _: u16) -> bool {
                self.0.load(std::sync::atomic::Ordering::SeqCst)
            }
            fn ssh(&self, _: &[String], _: &[u8], _: Duration) -> Result<Raw, String> {
                Err("not used".into())
            }
        }
        let up = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let r = Reach::with_carry(Path::new("/nonexistent"), Arc::new(Flip(up.clone())));
        let m = machine();
        let t = |s: i64| 1_000_000 + s * 1000;
        assert_eq!(r.down_since(&m.id, t(0)), None, "never looked at");
        r.find(&m, t(0));
        assert_eq!(r.down_since(&m.id, t(0)), None, "one miss");
        r.find(&m, t(120));
        r.find(&m, t(240));
        assert_eq!(r.down_since(&m.id, t(240)), None);
        r.find(&m, t(360));
        assert_eq!(r.down_since(&m.id, t(360)), Some(t(0)));
        assert_eq!(r.down_since(&m.id, t(360) + STALE_LOOK_MS + 1), None);
        // after a gap with no look the silence starts again
        r.find(&m, t(2_000));
        assert_eq!(r.down_since(&m.id, t(2_000)), None);
        up.store(true, std::sync::atomic::Ordering::SeqCst);
        r.find(&m, t(2_120));
        assert_eq!(r.down_since(&m.id, t(2_120)), None);
    }

    struct Says(&'static str);

    impl Carry for Says {
        fn answers(&self, _: &str, _: u16) -> bool {
            self.0 != "off"
        }
        fn ssh(&self, _: &[String], _: &[u8], _: Duration) -> Result<Raw, String> {
            Ok(Raw {
                status: 255,
                stdout: Vec::new(),
                stderr: self.0.into(),
            })
        }
    }

    struct Exits(i32, &'static str);

    impl Carry for Exits {
        fn answers(&self, _: &str, _: u16) -> bool {
            true
        }
        fn ssh(&self, _: &[String], _: &[u8], _: Duration) -> Result<Raw, String> {
            Ok(Raw {
                status: self.0,
                stdout: Vec::new(),
                stderr: self.1.into(),
            })
        }
    }

    #[test]
    fn a_start_that_ran_on_the_device_is_never_said_to_have_sent_nothing() {
        let denied = "claude@x: Permission denied (publickey).";
        for (status, want, failed) in [
            (255, Trouble::LoginRefused, false),
            (1, Trouble::Broke, true),
        ] {
            let r = Reach::with_carry(Path::new("/nowhere"), Arc::new(Exits(status, denied)));
            let e = r
                .start(&machine(), 0, "J-1", "true", 0, 60, 10)
                .unwrap_err();
            assert_eq!(e.trouble, want, "{status}: {}", e.message);
            assert_eq!(e.message.starts_with(START_FAILED), failed, "{}", e.message);
        }
    }

    #[test]
    fn a_job_folder_with_no_process_yet_is_gone_not_lost() {
        let r = here("nopid");
        let job = r.dir.join(".hydrap0id/jobs/J-9");
        std::fs::create_dir_all(&job).unwrap();
        for e in [
            r.check(&machine(), 0, "J-9", 0, 10).unwrap_err(),
            r.stop(&machine(), 0, "J-9", 10).unwrap_err(),
        ] {
            assert_eq!(e.trouble, Trouble::NoSuchJob, "{}", e.message);
        }
        // one that ended is still reported
        for (name, text) in [("exit", "0"), ("out", ""), ("err", "")] {
            std::fs::write(job.join(name), text).unwrap();
        }
        let done = r.check(&machine(), 0, "J-9", 0, 10).unwrap();
        assert_eq!(done.state, JobState::Done);
    }

    #[test]
    fn trouble_is_told_apart() {
        for (says, want) in [
            ("off", Trouble::Off),
            (
                "claude@x: Permission denied (publickey).",
                Trouble::LoginRefused,
            ),
            ("Host key verification failed.", Trouble::NotTheSame),
            (
                "ssh: connect to host x port 22: Connection refused",
                Trouble::Off,
            ),
            ("something else", Trouble::Broke),
        ] {
            let r = Reach::with_carry(Path::new("/nowhere"), Arc::new(Says(says)));
            let e = r.check(&machine(), 0, "J-1", 0, 10).unwrap_err();
            assert_eq!(e.trouble, want, "{says}: {}", e.message);
        }
    }

    #[test]
    fn the_command_line_uses_only_our_key_and_pins_the_device() {
        let r = Reach::with_carry(Path::new("/s"), Arc::new(Says("")));
        let a = r.args(
            &machine(),
            "DV-3",
            "bench.example",
            verb("check", "J-1", 0, 0, 10).join(" "),
        );
        let s = a.join(" ");
        for want in [
            "-F /dev/null",
            "BatchMode=yes",
            "IdentitiesOnly=yes",
            "StrictHostKeyChecking=accept-new",
            "HostKeyAlias=DV-3",
            "UserKnownHostsFile=/s/known/DV-3",
            "-i /s/id",
            "-l claude -- bench.example",
        ] {
            assert!(s.contains(want), "missing {want}");
        }
        assert!(!valid_address("-oProxyCommand=x") && !valid_address("a b") && !valid_address(""));
        assert!(valid_address("bench.local") && valid_address("fd00::1"));
        assert!(valid_login("claude") && !valid_login("-l") && !valid_login("a b"));
    }

    /// Every `ssh` waits until the test lets go, then fails as a timeout does.
    #[derive(Default)]
    struct Stuck {
        /// (running now, the most at once, let go)
        state: Mutex<(usize, usize, bool)>,
        changed: std::sync::Condvar,
    }

    impl Carry for Stuck {
        fn answers(&self, _: &str, _: u16) -> bool {
            true
        }
        fn ssh(&self, _: &[String], _: &[u8], _: Duration) -> Result<Raw, String> {
            let mut s = self.state.lock().unwrap();
            s.0 += 1;
            s.1 = s.1.max(s.0);
            self.changed.notify_all();
            while !s.2 {
                s = self.changed.wait(s).unwrap();
            }
            s.0 -= 1;
            Err("the device stopped answering".into())
        }
    }

    #[test]
    fn ft2016_one_call_over_the_cap_is_refused_and_a_timeout_frees_its_place() {
        let carry = Arc::new(Stuck::default());
        let r = Reach::with_carry(&std::env::temp_dir(), carry.clone());
        let m = machine();
        let ask = || {
            r.start(&m, 0, "J-1", "true", 0, 60, 1000)
                .unwrap_err()
                .trouble
        };
        std::thread::scope(|s| {
            let held: Vec<_> = (0..IN_FLIGHT_MAX).map(|_| s.spawn(ask)).collect();
            let (full, wait) = carry
                .changed
                .wait_timeout_while(carry.state.lock().unwrap(), Duration::from_secs(30), |s| {
                    s.0 < IN_FLIGHT_MAX
                })
                .unwrap();
            let timed_out = wait.timed_out();
            drop(full);
            let extra = s.spawn(ask);
            // at the limit a check and a stop still reach the device
            let check = s.spawn(|| r.check(&m, 0, "J-1", 0, 1000).unwrap_err().trouble);
            let stop = s.spawn(|| r.stop(&m, 0, "J-1", 1000).unwrap_err().trouble);
            let (through, short) = carry
                .changed
                .wait_timeout_while(carry.state.lock().unwrap(), Duration::from_secs(30), |s| {
                    s.0 < IN_FLIGHT_MAX + 2
                })
                .unwrap();
            let not_through = short.timed_out();
            drop(through);
            let refused_by = Instant::now() + Duration::from_secs(30);
            while !extra.is_finished() && Instant::now() < refused_by {
                std::thread::sleep(Duration::from_millis(10));
            }
            // let go before any assert: a failure must not hang the scope
            carry.state.lock().unwrap().2 = true;
            carry.changed.notify_all();
            assert!(!timed_out, "the calls did not all start");
            assert!(!not_through, "a check or a stop was refused");
            assert_eq!(check.join().unwrap(), Trouble::Broke);
            assert_eq!(stop.join().unwrap(), Trouble::Broke);
            assert_eq!(extra.join().unwrap(), Trouble::NotNow);
            for h in held {
                assert_eq!(h.join().unwrap(), Trouble::Broke);
            }
        });
        // every place is free again: the next call reaches the device
        assert_eq!(ask(), Trouble::Broke);
        assert_eq!(carry.state.lock().unwrap().1, IN_FLIGHT_MAX + 2);
    }

    /// Refuses the `n`th thread and every one after it.
    fn full_from(n: u32) -> impl FnMut() -> std::io::Result<()> {
        let mut asked = 0;
        move || {
            asked += 1;
            if asked < n {
                Ok(())
            } else {
                Err(std::io::Error::from(std::io::ErrorKind::WouldBlock))
            }
        }
    }

    #[test]
    fn ft2016_a_thread_that_cannot_start_is_an_error_and_leaves_no_child() {
        for n in 1..=3 {
            let child = Command::new("sleep")
                .arg("100")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let pid = child.id().to_string();
            let e = talk(child, b"x", Duration::from_secs(30), &mut full_from(n)).unwrap_err();
            assert!(e.starts_with("cannot run ssh"), "thread {n}: {e}");
            // a zombie would still take a signal
            let there = Command::new("kill")
                .args(["-0", &pid])
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert!(!there.success(), "thread {n} left the child behind");
        }
    }

    #[test]
    fn ft2016_a_look_that_cannot_start_threads_still_sees_every_device() {
        let r = Reach::with_carry(&std::env::temp_dir(), Arc::new(Stuck::default()));
        let list: Vec<Machine> = (1..=3)
            .map(|n| Machine {
                id: format!("DV-{n}"),
                ..machine()
            })
            .collect();
        assert!(r.look_with(&list, 0, &mut full_from(2)));
        for m in &list {
            assert!(r.seen(&m.id).is_some_and(|s| s.up), "{}", m.id);
        }
        assert!(!r.look(&list, 0));
    }
}
