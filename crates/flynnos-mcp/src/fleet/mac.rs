//! Updating the Tentacle on a Mac (FT-1380).
//!
//! A Mac is not a Linux box: the program lives in
//! `/usr/local/libexec/flynnos/tentacle` (root-owned, never on the login's
//! PATH), the service is a launchd job (`org.flynnos.tentacle`, run as the
//! hidden user `_tentacle`), and there is no `systemctl` or `sha256sum`. So
//! the Linux probe saw "no Tentacle here" and the Linux install could not run.
//!
//! The same protections as Linux, with the Mac's own commands:
//! - a verified download (checksum line, attestation and the installer pinned
//!   to the file at the tag are checked on ARCADE; the Mac copies the files
//!   into a root-owned 0700 folder, checks the sums and the pinned installer
//!   hash again THERE, and unpacks and runs only from there);
//! - ARCADE is the canary first (the rollout order is unchanged);
//! - a health check: the job is running, the program says the new version and
//!   Kora has a fresh heartbeat from it;
//! - the old log job file is kept as `tentacle-oslog.prev.plist`, and going
//!   back puts it back and reloads that job (FT-1852);
//! - the old program is kept as `tentacle.prev`. A failure is judged from the
//!   Mac's real state (never from how far a script says it got): only when the
//!   program really was switched, or the job is not running, is `tentacle.prev`
//!   put back, the job loaded again if it is not loaded, and the result
//!   health-checked. "Restored" is said only when that passes.
//!
//! Failures here halt the Macs only (`halted-mac-<version>`), never the Linux
//! devices, and a Mac that could not be put back waits with a ticket instead
//! of holding the fleet up.
//!
//! Rights: only `sudo -n` (no password) is ever used, exactly like the Linux
//! devices. If the login has no such right, nothing is changed: the device is
//! "waiting" with a plain ticket for Flynn. No rule is ever added.
//!
//! Sleep: a Mac that does not answer is "waiting" (not a failure). The install
//! refuses to start on battery (closing the lid would sleep it half way), holds
//! the Mac awake (`caffeinate`, thirty minutes, then it lets go by itself), and
//! ignores a dropped connection (SIGHUP/SIGPIPE) so a cut line cannot stop the
//! installer half way; the next step waits for it to finish and then looks.

use super::release::Version;
use super::rollout::{
    Ctx, Dev, Outcome, RunErr, already, announce, check_health_for, clean, run, ticket_failure,
    ticket_once,
};
use super::script::{self, Kind};
use super::state::Pending;

/// Where the program is on a Mac.
pub const PROGRAM: &str = "/usr/local/libexec/flynnos/tentacle";
/// The launchd job.
pub const JOB: &str = "system/org.flynnos.tentacle";

/// The install script's own refusals, all before anything is changed. They
/// are private codes (64 and up): no tool the script runs can be mistaken
/// for one (curl alone uses 6, 7, 22, 28 ...).
pub const EXIT_NOT_INSTALLED: i32 = 64;
pub const EXIT_NO_RIGHT: i32 = 65;
pub const EXIT_ON_BATTERY: i32 = 66;
pub const EXIT_NO_HOLD: i32 = 67;
pub const EXIT_NOT_ROOT_OWNED: i32 = 68;
pub const EXIT_HASH: i32 = 69;
/// The rollback script's refusals: no `tentacle.prev`, or not the expected one.
pub const EXIT_NO_PREV: i32 = 70;
pub const EXIT_PREV_WRONG: i32 = 71;
/// The old program is back but the old log job did not load.
pub const EXIT_LOG_JOB: i32 = 72;
/// The old program is back but the Tentacle did not restart. The log job was
/// still put back.
pub const EXIT_RESTART: i32 = 73;
/// What the root log job appends to.
const OSLOG_FILE: &str = "/var/db/tentacle-oslog/oslog.ndjson";

/// How long the Mac is held awake: the install (up to 20 minutes) plus the
/// health wait, with room to spare.
pub const HOLD_S: u32 = 1800;

/// System tools first, so a login's own PATH can never put another `sudo`,
/// `shasum` or `launchctl` in front of the real ones.
const PATH_LINE: &str = "PATH=\"/usr/bin:/bin:/usr/sbin:/sbin:/usr/local/bin:/opt/homebrew/bin\"";

/// Where things are: the real Mac's places, or a test's own folders.
#[derive(Clone, Debug)]
pub struct Env {
    pub path_line: String,
    pub etc: String,
    pub libexec: String,
    /// A root-owned folder the downloaded files are staged in.
    pub stage: String,
    pub daemons: String,
    /// The log job's file.
    pub oslog: String,
}

impl Env {
    pub fn real() -> Env {
        Env {
            path_line: PATH_LINE.to_owned(),
            etc: "/etc/tentacle".into(),
            libexec: "/usr/local/libexec/flynnos".into(),
            stage: "/private/var/db".into(),
            daemons: "/Library/LaunchDaemons".into(),
            oslog: OSLOG_FILE.into(),
        }
    }

    fn fill(&self, t: &str) -> String {
        t.replace("@PRELUDE@", PRELUDE)
            .replace("@PATH@", &self.path_line)
            .replace("@ETC@", &script::q(&self.etc))
            .replace("@LIBEXEC@", &script::q(&self.libexec))
            .replace("@STAGE@", &script::q(&self.stage))
            .replace("@DAEMONS@", &script::q(&self.daemons))
            .replace("@OSLOG@", &script::q(&self.oslog))
            .replace("@JOB@", JOB)
            .replace("@HOLD@", &HOLD_S.to_string())
    }
}

/// What the Mac probe found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacProbe {
    pub installed: Option<Version>,
    /// The launchd job is running.
    pub running: bool,
    /// `sudo -n` works for the updater's login (no password asked).
    pub sudo: bool,
    /// On mains power (not battery).
    pub ac: bool,
}

/// Nothing here changes anything. `sudo -n true` only asks whether a
/// password would be needed.
pub fn probe() -> String {
    format!(
        r#"{PATH_LINE}
echo "os=$(uname -s 2>/dev/null)"
echo "tentacle=$({PROGRAM} --version 2>/dev/null | head -n 1)"
echo "active=$({{ sudo -n launchctl print {JOB} 2>/dev/null || launchctl print {JOB} 2>/dev/null; }} | sed -n 's/^[[:space:]]*state = //p' | head -n 1)"
if sudo -n true >/dev/null 2>&1; then echo sudo=1; else echo sudo=0; fi
if pmset -g batt 2>/dev/null | head -n 1 | grep -q 'AC Power'; then echo ac=1; else echo ac=0; fi
"#
    )
}

pub fn parse_probe(out: &str) -> MacProbe {
    let mut p = MacProbe {
        installed: None,
        running: false,
        sudo: false,
        ac: false,
    };
    for l in out.lines() {
        let Some((k, v)) = l.split_once('=') else {
            continue;
        };
        match k {
            "tentacle" => {
                p.installed = v.trim().strip_prefix("tentacle ").and_then(Version::parse);
            }
            "active" => p.running = v.trim() == "running",
            "sudo" => p.sudo = v.trim() == "1",
            "ac" => p.ac = v.trim() == "1",
            _ => {}
        }
    }
    p
}

/// Same two lines the Linux health check prints, so one parser serves both:
/// `active=active` when the job is running, and `version=` of the program.
pub fn health() -> String {
    format!(
        r#"{PATH_LINE}
st=$({{ sudo -n launchctl print {JOB} 2>/dev/null || launchctl print {JOB} 2>/dev/null; }} | sed -n 's/^[[:space:]]*state = //p' | head -n 1)
if [ "$st" = running ]; then echo active=active; else echo "active=$st"; fi
echo "version=$({PROGRAM} --version 2>/dev/null | head -n 1 | sed 's/^tentacle //')"
"#
    )
}

/// Waits (up to five minutes) until no fleet install is still running on the
/// Mac, for the case that the connection dropped while the installer ran.
/// `[t]` keeps the command from matching itself.
pub fn wait_idle() -> String {
    wait_idle_with(PATH_LINE)
}

pub fn wait_idle_with(path_line: &str) -> String {
    format!(
        r#"{path_line}
n=0
while pgrep -f '[t]entacle-fleet\.[A-Za-z0-9]+/.*install\.sh' >/dev/null 2>&1 && [ "$n" -lt 60 ]; do
  sleep 5
  n=$((n + 1))
done
"#
    )
}

/// What the Mac install needs.
pub struct MacInstall<'a> {
    pub version: Version,
    pub target: &'a str,
    pub tar_sha: &'a str,
    pub install_sh_sha: &'a str,
    pub repo: &'a str,
}

/// Common start of the install and rollback scripts.
const PRELUDE: &str = r#"set -euo pipefail
trap '' HUP PIPE
@PATH@
L=@LIBEXEC@
say() { { echo "$1" >&2; } 2>/dev/null || true; }
CAF=""
W=""
S=""
cleanup() {
  local rc=$?
  if [ -n "$W" ]; then rm -rf "$W"; fi
  if [ -n "$S" ]; then sudo -n rm -rf "$S" >/dev/null 2>&1 || true; fi
  # the hold is let go on every failure; on success it covers the health wait
  if [ "$rc" -ne 0 ] && [ -n "$CAF" ]; then kill "$CAF" 2>/dev/null || true; fi
}
trap cleanup EXIT
refuse() {
  say "$2"
  if [ -n "$CAF" ]; then kill "$CAF" 2>/dev/null || true; fi
  exit "$1"
}
rootdir() {
  local m
  m=$(stat -f '%u %Lp' "$1") || return 1
  [ "${m%% *}" = 0 ] && [ $((8#${m##* } & 8#022)) -eq 0 ]
}
hold_awake() {
  caffeinate -i -s -t @HOLD@ >/dev/null 2>&1 &
  CAF=$!
  kill -0 "$CAF" 2>/dev/null || { CAF=""; refuse 67 'could not hold the Mac awake'; }
}
check_root_owned() {
  local d
  for d in /usr /usr/local /usr/local/libexec "$L"; do
    if [ -e "$d" ]; then
      rootdir "$d" || refuse 68 "$d is not owned by root, or others can write to it"
    fi
  done
}
"#;

const INSTALL: &str = r#"@PRELUDE@
ETC=@ETC@
[ "$(uname -s)" = Darwin ] && [ "$(uname -m)" = arm64 ] || refuse 64 'not an Apple Silicon Mac'
[ -f "$ETC/tentacle.toml" ] || refuse 64 'no Tentacle is installed here: not enrolling'
hold_awake
b=$(pmset -g batt 2>/dev/null | head -n 1 || true)
case "$b" in
  *'AC Power'*) ;;
  *) refuse 66 'on battery: not updating a Mac that may sleep half way' ;;
esac
sudo -n true >/dev/null 2>&1 || refuse 65 'the updater login has no admin right without a password here'
check_root_owned
cur=$("$L/tentacle" --version 2>/dev/null || true)
if [ "$cur" = 'tentacle @VER@' ]; then
  say 'already @VER@'
  kill "$CAF" 2>/dev/null || true
  exit 0
fi
W=$(mktemp -d)
S=$(sudo -n mktemp -d @STAGE@/tentacle-fleet.XXXXXX)
F=@FILE@
curl -fsSL --max-time 300 -o "$W/$F" @URL@
printf '%s  %s\n' @SHA@ "$F" > "$W/SHA256SUMS"
sudo -n install -o root -g wheel -m 0600 "$W/$F" "$S/$F"
sudo -n install -o root -g wheel -m 0600 "$W/SHA256SUMS" "$S/SHA256SUMS"
rm -rf "$W"
sudo -n bash -c 'cd "$1" && shasum -a 256 -c --strict SHA256SUMS' _ "$S"
sudo -n tar -C "$S" -xzf "$S/$F"
D="$S/@DIR@/dist"
[ "$(sudo -n shasum -a 256 "$D/macos/install.sh" | cut -d' ' -f1)" = @PIN@ ] || refuse 69 'the Mac install.sh does not match the pinned hash'
if [ -x "$L/tentacle" ]; then
  sudo -n rm -f "$L/tentacle.prev.new"
  sudo -n install -o root -g wheel -m 0755 "$L/tentacle" "$L/tentacle.prev.new"
  sudo -n mv -f "$L/tentacle.prev.new" "$L/tentacle.prev"
  { echo FLEET_PREV_SAVED; } 2>/dev/null || true
fi
J=@DAEMONS@/org.flynnos.tentacle-oslog.plist
if [ -f "$J" ]; then
  sudo -n install -o root -g wheel -m 0644 "$J" "$L/tentacle-oslog.prev.plist"
else
  sudo -n rm -f "$L/tentacle-oslog.prev.plist"
fi
args=(--tarball "$S/$F" --sums "$S/SHA256SUMS" --attested-elsewhere --config "$ETC/tentacle.toml")
[ ! -f "$ETC/kora.pub" ] || args+=(--kora-pub "$ETC/kora.pub")
rc=0
sudo -n bash -c 'log=$1; shift; exec "$@" >"$log" 2>&1' _ "$S/install.log" bash "$D/macos/install.sh" "${args[@]}" || rc=$?
sudo -n tail -n 40 "$S/install.log" >&2 2>/dev/null || true
exit "$rc"
"#;

const ROLLBACK: &str = r#"@PRELUDE@
hold_awake
check_root_owned
[ -x "$L/tentacle.prev" ] || refuse 70 'no tentacle.prev to go back to'
[ "$("$L/tentacle.prev" --version 2>/dev/null | head -n 1)" = 'tentacle @EXPECT@' ] || refuse 71 'tentacle.prev is not @EXPECT@: not restoring it'
sudo -n rm -f "$L/tentacle.new"
sudo -n install -o root -g wheel -m 0755 "$L/tentacle.prev" "$L/tentacle.new"
sudo -n mv -f "$L/tentacle.new" "$L/tentacle"
# a failed restart is said at the end: the old log job goes back either way
rc=0
if sudo -n launchctl print @JOB@ >/dev/null 2>&1; then
  sudo -n launchctl kickstart -k @JOB@ || rc=$?
else
  { sudo -n launchctl enable @JOB@ && sudo -n launchctl bootstrap system @DAEMONS@/org.flynnos.tentacle.plist; } || rc=$?
fi
J=@DAEMONS@/org.flynnos.tentacle-oslog.plist
P=$L/tentacle-oslog.prev.plist
if [ -f "$P" ] && ! cmp -s "$P" "$J"; then
  sudo -n install -o root -g wheel -m 0644 "$P" "$J" || refuse 72 'could not put the old log job back'
  sudo -n launchctl bootout system/org.flynnos.tentacle-oslog >/dev/null 2>&1 || true
  # bootout returns before the job is gone
  n=0
  while sudo -n launchctl print system/org.flynnos.tentacle-oslog >/dev/null 2>&1 && [ "$n" -lt 50 ]; do
    sleep 0.2
    n=$((n + 1))
  done
  sudo -n launchctl enable system/org.flynnos.tentacle-oslog || refuse 72 'could not enable the old log job'
  sudo -n launchctl bootstrap system "$J" || refuse 72 'could not load the old log job'
fi
[ "$rc" -eq 0 ] || refuse 73 'the old program is back, the Tentacle did not restart'
"#;

/// After an update: is the log job loaded, and does it write? `FLEET_OSLOG=ok`
/// or why not. A quiet Mac may log nothing for a long time, so before it is
/// called broken the job is restarted once: `log` writes a first line at
/// every start.
const LOG_CHECK: &str = r#"@PATH@
F=@OSLOG@
say() { echo "FLEET_OSLOG=$1"; exit 0; }
n=0
until sudo -n launchctl print system/org.flynnos.tentacle-oslog 2>/dev/null | grep -q 'state = running'; do
  n=$((n + 1))
  [ "$n" -lt 12 ] || say 'the log job is not running'
  sleep 5
done
look() { sudo -n stat -f '%m %z %i' "$F" 2>/dev/null || true; }
# does the file differ from the look `$1`?
changes() {
  local n=0
  while [ "$n" -lt 6 ]; do
    sleep 5
    [ "$(look)" = "$1" ] || return 0
    n=$((n + 1))
  done
  return 1
}
read -r at size _ <<<"$(look)" || true
if [ "${size:-0}" -gt 0 ] && [ $(($(date +%s) - ${at:-0})) -le @SINCE@ ]; then say ok; fi
if changes "$(look)"; then say ok; fi
# looked at before the restart: the new start writes its line at once
was=$(look)
sudo -n launchctl kickstart -k system/org.flynnos.tentacle-oslog >/dev/null 2>&1 || say 'the log job could not be restarted'
if changes "$was"; then say ok; fi
say 'the log job writes nothing'
"#;

/// [`LOG_CHECK`]. A file written within `since_s` seconds passes at once;
/// below zero, only a change seen now does.
pub fn log_check(since_s: i64) -> String {
    log_check_with(&Env::real(), since_s)
}

pub fn log_check_with(env: &Env, since_s: i64) -> String {
    env.fill(LOG_CHECK).replace("@SINCE@", &since_s.to_string())
}

/// How a failed health check after an install begins.
const NOT_HEALTHY: &str = "not healthy after the install";

/// `why` with a further health check's answer, its lead not said twice.
fn and_also(why: &str, more: &str) -> String {
    let lead = format!("{NOT_HEALTHY}: ");
    let more = match more.strip_prefix(&lead) {
        Some(rest) if why.contains(NOT_HEALTHY) => rest,
        _ => more,
    };
    if why.contains(more) {
        why.to_owned()
    } else {
        format!("{why}; {more}")
    }
}

/// Run [`log_check`]. `done`: when the install ended, if that is known. A
/// Mac that cannot be asked sets `blind`: that says nothing about the job.
pub(super) fn log_job_says(cx: &mut Ctx, d: &Dev, done: Option<i64>) -> Result<(), String> {
    let since = done.map_or(-1, |t| (cx.clock.now_ms() - t).max(0) / 1000);
    let why = match run(
        cx,
        d,
        &log_check(since),
        "tentacle update: check the log job",
        4,
    ) {
        Ok(o) => match o
            .stdout
            .lines()
            .find_map(|l| l.strip_prefix("FLEET_OSLOG="))
        {
            Some("ok") => return Ok(()),
            Some(why) => clean(why, 80),
            None => {
                cx.blind = true;
                "the log job check did not answer".into()
            }
        },
        Err(RunErr::Off(m) | RunErr::Other(m)) => {
            cx.blind = true;
            format!("device: {}", clean(&m, 100))
        }
    };
    Err(why)
}

/// The log job after an update. `Err` only when it worked before the update
/// and does not now: that is the update's fault. Else the new version is
/// kept, with a ticket that says only what was established (FT-1880): a
/// check that could not be asked is not a job that is broken.
pub(super) fn log_job_after(cx: &mut Ctx, d: &Dev, done: Option<i64>) -> Result<(), String> {
    let Err(why) = log_job_says(cx, d, done) else {
        return Ok(());
    };
    let before = cx.state.log_worked(&d.id);
    if before == Some(true) {
        return Err(format!("{NOT_HEALTHY}: {why}"));
    }
    let asked = !cx.blind;
    cx.blind = false;
    let v = cx.v.version;
    let title = if asked {
        "the log job does not write"
    } else {
        "the log job could not be checked"
    };
    let subject = clean(&format!("{}: {title}", d.name), 80);
    let then = match before {
        Some(_) => {
            "its log job was not writing before the update either (or there was none), so the update did not break it"
        }
        None => {
            "whether its log job wrote before the update could not be checked, so it is not known whether the update broke it"
        }
    };
    let body = format!(
        "Tentacle {v} was installed on {name} ({id}) and is kept: {then}. Now: {why}. Look at `launchctl print system/org.flynnos.tentacle-oslog` and /var/log/org.flynnos.tentacle-oslog.err there. Parent: {epic}.",
        name = d.name,
        id = d.id,
        epic = cx.cfg.epic,
    );
    let key = format!("tentacle-update-logjob-{v}-{}", d.id);
    ticket_once(cx, &format!("logjob-{v}-{}", d.id), &key, &subject, &body);
    Ok(())
}

pub fn install(i: &MacInstall) -> String {
    install_with(&Env::real(), i)
}

pub fn install_with(env: &Env, i: &MacInstall) -> String {
    let v = i.version;
    let f = v.tarball(i.target);
    let dir = format!("tentacle-{v}-{}", i.target);
    let url = format!(
        "https://github.com/{}/releases/download/{}/{}",
        i.repo,
        v.tag(),
        f
    );
    env.fill(INSTALL)
        .replace("@VER@", &v.to_string())
        .replace("@FILE@", &script::q(&f))
        .replace("@URL@", &script::q(&url))
        .replace("@SHA@", &script::q(i.tar_sha))
        .replace("@PIN@", &script::q(i.install_sh_sha))
        .replace("@DIR@", &dir)
}

/// Put `tentacle.prev` back and make sure the job is loaded and restarted. It
/// refuses (exit 71) unless `tentacle.prev` is exactly `expect`, the version
/// that ran before the install, and (exit 70) when there is none.
pub fn rollback(expect: Version) -> String {
    rollback_with(&Env::real(), expect)
}

pub fn rollback_with(env: &Env, expect: Version) -> String {
    env.fill(ROLLBACK).replace("@EXPECT@", &expect.to_string())
}

/// The newest lines of the Tentacle's own error file, for the ticket.
pub fn logs() -> String {
    format!(
        "{PATH_LINE}\nsudo -n tail -n 60 /var/log/org.flynnos.tentacle.err 2>&1 | tail -n 60 || true\n"
    )
}

/// The plain ticket for a Mac the updater cannot change by itself. Every
/// sentence is true of what `install.sh` does.
pub fn hand_ticket(
    name: &str,
    id: &str,
    have: Version,
    to: Version,
    why: &str,
    epic: &str,
) -> (String, String) {
    let subject = clean(
        &format!("{name}: Tentacle {have} needs a hand update to {to}"),
        80,
    );
    let body = format!(
        "tentacle-fleet did not change {name} ({id}): {why}\n\nThe Tentacle there is {have}; the release is {to}. Nothing was installed, moved or restarted by the updater, and no rule was added.\n\nYour choices (the updater does neither):\n1. Update it once by hand. In your own login on that Mac, from a copy of the release's macos folder, run `sudo bash install.sh`. It asks for your password once. It replaces the program file (/usr/local/libexec/flynnos/tentacle), may reload the log job (org.flynnos.tentacle-oslog) if its file changed, and restarts the Tentacle. It keeps the config and the key. Without a downloaded tarball it needs `gh` signed in as you to check the download; otherwise run verify-release.sh on a trusted machine and pass --tarball, --sums and --attested-elsewhere. It allows nothing later: the next release needs the same again.\n2. Let the updater's login use admin rights without a password on this Mac, as the other devices already do. That is one line in a sudoers file and lets that login run any command as admin without asking, so it is a bigger step than 1.\n\nParent: {epic}."
    );
    (subject, body)
}

/// Not found at the known path. When Kora hears a version from the device
/// the answer is never "not installed".
fn hand_or_missing(cx: &mut Ctx, d: &Dev, p: &MacProbe) -> Outcome {
    let sp = script::Probe {
        arch: "arm64".into(),
        kind: Kind::Mac,
        installed: p.installed,
        active: p.running,
    };
    already(cx, d, &sp).unwrap_or_else(|| Outcome::Unreachable("no Mac probe result".into()))
}

/// Count one more time this failure happened on this device for this version
/// and say whether it is the time (`at`) to ticket it. The ticket fires once at
/// the source: the count passes `at` exactly once, whatever the ticket
/// service does with repeats. A dry run counts nothing and files nothing.
fn fire_at(cx: &mut Ctx, d: &Dev, code: i32, at: u32) -> bool {
    !cx.cfg.dry_run && cx.state.repeat_bump(&d.id, cx.v.version, code) == at
}

/// Like [`fire_at`], for a ticket that is tried from the `at`th time until it
/// is filed. Forgotten with the counters after a good install.
fn fire_from(cx: &mut Ctx, d: &Dev, code: i32, at: u32, key: &str, subject: &str, body: &str) {
    if !cx.cfg.dry_run && cx.state.repeat_bump(&d.id, cx.v.version, code) >= at {
        let told = format!("mac-{}-{}-{code}", d.id, cx.v.version);
        ticket_once(cx, &told, key, subject, body);
    }
}

fn file_hand_ticket(cx: &mut Ctx, d: &Dev, have: Version, why: &str) {
    if !fire_at(cx, d, EXIT_NO_RIGHT, 1) {
        return;
    }
    let (subject, body) = hand_ticket(&d.name, &d.id, have, cx.v.version, why, &cx.cfg.epic);
    let key = format!("tentacle-update-hand-{}-{}", cx.v.version, d.id);
    let _ = cx.flynn.file_ticket(&key, &subject, &body);
}

/// Put `have` back and prove it. The note says "restored" only when the
/// program is back, the job runs it and Kora hears it. A restore that fails
/// is said plainly; the caller halts the Macs only and clears the pending
/// record so nothing else waits for it.
pub(super) fn restore(cx: &mut Ctx, d: &Dev, have: Version) -> String {
    announce(cx, d, "rollback");
    let rb = run(
        cx,
        d,
        &rollback(have),
        "tentacle update failed: put the old program back",
        5,
    );
    match rb {
        Ok(o) if o.ok() => cx.unsure = false,
        Ok(o) => {
            let line = clean(o.stderr.lines().last().unwrap_or(""), 120);
            let why = match o.exit {
                EXIT_NO_PREV | EXIT_PREV_WRONG => "nothing was overwritten",
                EXIT_LOG_JOB => "the old program is back, the old log job is not",
                EXIT_RESTART => "the old program is back, the Tentacle did not restart",
                _ => "the Mac may be left on the new program",
            };
            return format!("RESTORE FAILED (exit {}): {line}; {why}", o.exit);
        }
        Err(RunErr::Off(m) | RunErr::Other(m)) => {
            cx.unsure = true;
            return format!("RESTORE FAILED: {}", clean(&m, 120));
        }
    }
    match check_health_for(cx, d, have, None, false) {
        Ok(()) => format!("restored: {have} is back, running and heard by Kora"),
        Err(e) => format!("RESTORE FAILED: {have} was put back but is not healthy: {e}"),
    }
}

/// The install or its health check failed (or the line dropped): look at the
/// Mac as it really is, then decide. Never judged from a script's own
/// progress words.
pub(super) fn settle(
    cx: &mut Ctx,
    d: &Dev,
    have: Version,
    why: &str,
    code: Option<i32>,
) -> Outcome {
    // the installer may still be running if the connection dropped
    let _ = run(
        cx,
        d,
        &wait_idle(),
        "tentacle update: wait for a running install",
        8,
    );
    let hl = match run(
        cx,
        d,
        &health(),
        "tentacle update: look at the Mac again",
        2,
    ) {
        Ok(o) => script::parse_health(&o.stdout),
        Err(RunErr::Off(m)) => {
            // pending stays: the next contact settles it
            return Outcome::Waiting(format!(
                "asleep or away ({}); looked at again at the next contact",
                clean(&m, 80)
            ));
        }
        Err(RunErr::Other(m)) => return Outcome::Unreachable(clean(&m, 120)),
    };
    if hl.active && hl.version == Some(have) {
        // the installer is idle and the Mac answers: nothing is still running
        cx.unsure = false;
        // still the old program, running: the switch never happened
        cx.state.clear_pending(&d.id);
        // a download that keeps being refused (HTTP error, certificate) will
        // not mend itself: one ticket after three runs. Network drops never.
        if code == Some(23) {
            let key = format!("tentacle-update-disk-{}-{}", cx.v.version, d.id);
            let subject = clean(
                &format!("{}: no room to download Tentacle {}", d.name, cx.v.version),
                80,
            );
            let body = format!(
                "tentacle-fleet could not write the download of {} on {} (curl exit 23): the disk is probably full. Nothing was changed; the other devices are updated. Parent: {}.",
                cx.v.version, d.name, cx.cfg.epic
            );
            fire_from(cx, d, 23, 1, &key, &subject, &body);
        }
        if let Some(c @ (22 | 60)) = code {
            let key = format!("tentacle-update-stuck-{}-{}-{c}", cx.v.version, d.id);
            let subject = clean(
                &format!(
                    "{}: Tentacle {} download keeps failing",
                    d.name, cx.v.version
                ),
                80,
            );
            let body = format!(
                "tentacle-fleet could not download the Mac build of {} for {} three runs in a row (curl exit {c}: {}). Nothing was changed on the Mac and the old Tentacle {have} is running. This does not usually mend itself: check that the release asset is reachable from that Mac. Parent: {}.",
                cx.v.version,
                d.name,
                if c == 22 {
                    "the server refused it"
                } else {
                    "the certificate was refused"
                },
                cx.cfg.epic
            );
            fire_from(cx, d, c, 3, &key, &subject, &body);
        }
        return Outcome::Waiting(format!(
            "the install did not go through ({}); the old Tentacle {have} is still running and nothing was changed; tried again next run",
            clean(why, 160)
        ));
    }
    // the connection was lost and the new one runs: judge it by its health
    let mut why = why.to_owned();
    if code.is_none() && hl.active && hl.version == Some(cx.v.version) {
        // the window opened before the install may be nearly over (FT-1880)
        announce(cx, d, "macos");
        let mut health = check_health_for(cx, d, cx.v.version, None, false);
        if health.is_ok() {
            health = log_job_after(cx, d, None);
        }
        match health {
            Ok(()) => {
                cx.unsure = false;
                cx.state.clear_pending(&d.id);
                return Outcome::Updated(have.to_string());
            }
            Err(e) if cx.blind => return super::rollout::result_unknown(cx, &e),
            Err(e) => why = and_also(&why, &e),
        }
    }
    let note = restore(cx, d, have);
    let why = clean(&why, 200);
    ticket_failure(cx, d, &why, &note);
    // The Macs only: a problem here never stops the Linux devices, and a
    // Mac that could not be put back waits with its ticket.
    let _ = cx
        .state
        .halt_mac(cx.v.version, &format!("{}: {why}; {note}", d.name));
    cx.state.clear_pending(&d.id);
    Outcome::Failed(format!("{why}; {note}"))
}

pub(super) fn mac_flow(cx: &mut Ctx, d: &Dev) -> Outcome {
    cx.mac = true;
    if !cx.cfg.dry_run {
        // noted before the holds: a held Mac is never looked at further
        cx.state.note_kind(&d.id, "mac");
    }
    // the hold on all Macs, then the one on this Mac (FT-1380): each stops
    // every version (FT-1446) and only a hand removes it. All-Macs is read
    // first: a hand-over creates the per-Mac file before it removes
    // `hold-mac`, so it cannot fall between these two reads.
    if let Some(why) = cx.state.mac_hold() {
        return Outcome::Waiting(format!("Macs held: {}", clean(&why, 200)));
    }
    if let Some(why) = cx.state.mac_device_hold(&d.id) {
        return Outcome::Waiting(format!("held (hold-mac-{}): {}", d.id, clean(&why, 200)));
    }
    if let Some(why) = cx.state.halted_mac(cx.v.version) {
        return Outcome::Waiting(format!(
            "the Macs are halted on {} ({}); a newer release is tried by itself",
            cx.v.version,
            clean(&why, 120)
        ));
    }
    let out = match run(
        cx,
        d,
        &probe(),
        "tentacle update: look at the Mac (read only)",
        2,
    ) {
        Ok(o) => o,
        Err(RunErr::Off(m)) => {
            return Outcome::Waiting(format!(
                "asleep or away ({}); tried again at the next run",
                clean(&m, 80)
            ));
        }
        Err(RunErr::Other(m)) => return Outcome::Unreachable(clean(&m, 120)),
    };
    let p = parse_probe(&out.stdout);
    if p.installed.is_none() {
        return hand_or_missing(cx, d, &p);
    }
    let sp = script::Probe {
        arch: "arm64".into(),
        kind: Kind::Mac,
        installed: p.installed,
        active: p.running,
    };
    if let Some(o) = already(cx, d, &sp) {
        return o;
    }
    let have = p.installed.expect("checked");
    let pin = match &cx.v.mac {
        Ok(pin) => pin.clone(),
        Err(why) => {
            return Outcome::Waiting(format!(
                "no verified Mac build of {}: {}; nothing was changed",
                cx.v.version,
                clean(why, 160)
            ));
        }
    };
    if !p.sudo {
        let why = "the updater's login cannot use admin rights without a password here";
        file_hand_ticket(cx, d, have, why);
        return Outcome::Waiting(format!(
            "needs a hand update from {have} to {}: {why}; a ticket says how",
            cx.v.version
        ));
    }
    if !p.ac {
        return Outcome::Waiting(
            "on battery: not updating a Mac that may sleep half way; tried again when it is on power"
                .into(),
        );
    }
    if cx.cfg.dry_run {
        return Outcome::Waiting(format!("dry run: would update {have} to {}", cx.v.version));
    }
    // another install (a cut line from an earlier run) may still be running
    let _ = run(
        cx,
        d,
        &wait_idle(),
        "tentacle update: wait for a running install",
        8,
    );
    let script = install(&MacInstall {
        version: cx.v.version,
        target: super::release::MAC_TARGET,
        tar_sha: &pin.sha,
        install_sh_sha: &pin.install_sh,
        repo: &cx.cfg.repo,
    });
    // forgotten first: an old answer must not stand for this update
    if let Err(e) = cx.state.set_log_worked(&d.id, None) {
        return Outcome::Unreachable(e);
    }
    if let Err(e) = cx.state.set_pending(
        &d.id,
        &Pending {
            target: cx.v.version,
            prev: have,
            pikvm: false,
            mac: true,
            generation: None,
            made: None,
        },
    ) {
        return Outcome::Unreachable(format!("cannot record the install start: {e}"));
    }
    announce(cx, d, "macos");
    // a log job that is broken already is not the update's doing (FT-1863)
    let worked = match log_job_says(cx, d, None) {
        Ok(()) => Some(true),
        Err(_) if cx.blind => None,
        Err(_) => Some(false),
    };
    cx.blind = false;
    if let Err(e) = cx.state.set_log_worked(&d.id, worked) {
        cx.state.clear_pending(&d.id);
        return Outcome::Unreachable(e);
    }
    let started = cx.clock.now_ms();
    let res = run(
        cx,
        d,
        &script,
        &format!("tentacle update to {}", cx.v.version),
        20,
    );
    let mut code = None;
    let why = match res {
        Err(RunErr::Off(m)) => {
            cx.unsure = true;
            // went to sleep or away mid-install: the pending record stays and
            // the next contact looks at the Mac and puts the old one back if needed
            return Outcome::Waiting(format!(
                "went to sleep or away during the install ({}); looked at again at the next contact",
                clean(&m, 80)
            ));
        }
        Err(RunErr::Other(m)) => {
            cx.unsure = true;
            Some(format!(
                "the install command did not finish: {}",
                clean(&m, 120)
            ))
        }
        Ok(o) if o.ok() => None,
        Ok(o) if (EXIT_NOT_INSTALLED..=EXIT_HASH).contains(&o.exit) => {
            // the script's own refusal, before anything was changed
            cx.state.clear_pending(&d.id);
            let line = clean(o.stderr.lines().last().unwrap_or(""), 160);
            if o.exit == EXIT_NO_RIGHT {
                file_hand_ticket(cx, d, have, "the updater's login lost its admin right");
            }
            if matches!(
                o.exit,
                EXIT_NOT_INSTALLED | EXIT_NO_HOLD | EXIT_NOT_ROOT_OWNED
            ) && fire_at(cx, d, o.exit, 1)
            {
                // these never mend themselves: one ticket per version and device
                let key = format!("tentacle-update-stuck-{}-{}-{}", cx.v.version, d.id, o.exit);
                let subject = clean(
                    &format!("{}: Tentacle {} cannot start here", d.name, cx.v.version),
                    80,
                );
                let body = format!(
                    "tentacle-fleet stopped on {} before changing anything (exit {}): {line}. This will not mend itself, so it is ticketed once; the updater tries again each run. Nothing was installed. Parent: {}.",
                    d.name, o.exit, cx.cfg.epic
                );
                let _ = cx.flynn.file_ticket(&key, &subject, &body);
            }
            if o.exit == EXIT_HASH && fire_at(cx, d, EXIT_HASH, 1) {
                // a downloaded file that fails its own pinned hash is worth a look
                let key = format!("tentacle-update-hash-{}-{}", cx.v.version, d.id);
                let subject = clean(
                    &format!(
                        "{}: Mac build of {} failed its pinned hash",
                        d.name, cx.v.version
                    ),
                    80,
                );
                let body = format!(
                    "tentacle-fleet stopped on {} before changing anything: {line}. The files had passed the checks on ARCADE, so the download on the Mac differs. Nothing was installed. Parent: {}.",
                    d.name, cx.cfg.epic
                );
                let _ = cx.flynn.file_ticket(&key, &subject, &body);
            }
            return Outcome::Waiting(format!(
                "not started (exit {}): {line}; nothing was changed; tried again next run",
                o.exit
            ));
        }
        Ok(o) => {
            code = Some(o.exit);
            Some(format!(
                "install exit {}: {}",
                o.exit,
                clean(o.stderr.lines().last().unwrap_or(""), 160)
            ))
        }
    };
    let why = match why {
        Some(w) => Some(w),
        None => {
            let done = cx.clock.now_ms();
            // the checks get a window of their own: the one opened before the
            // install can be shorter than both checks and it (FT-1880)
            announce(cx, d, "macos");
            let mut health = super::rollout::check_health(cx, d, Some(started), false);
            if health.is_ok() {
                health = log_job_after(cx, d, Some(done));
            }
            match health {
                Ok(()) => None,
                // Kora or the Mac could not be asked: that says nothing about it
                Err(e) if cx.blind => return super::rollout::result_unknown(cx, &e),
                Err(e) => Some(e),
            }
        }
    };
    let Some(why) = why else {
        cx.state.clear_pending(&d.id);
        cx.state.repeat_reset(&d.id);
        return Outcome::Updated(have.to_string());
    };
    settle(cx, d, have, &why, code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    fn inst() -> MacInstall<'static> {
        MacInstall {
            version: Version(0, 3, 29),
            target: "aarch64-apple-darwin",
            tar_sha: "abc",
            install_sh_sha: "def",
            repo: "o/r",
        }
    }

    fn all_scripts() -> Vec<(&'static str, String)> {
        vec![
            ("install", install(&inst())),
            ("rollback", rollback(Version(0, 3, 2))),
            ("log_check", log_check(30)),
            ("logs", logs()),
            ("probe", probe()),
            ("health", health()),
            ("wait_idle", wait_idle()),
        ]
    }

    #[test]
    fn the_probe_reads_the_mac_path_the_linux_probe_could_not() {
        let p = probe();
        assert!(p.contains("/usr/local/libexec/flynnos/tentacle --version"));
        assert!(p.contains("launchctl print system/org.flynnos.tentacle"));
        assert!(!p.contains("systemctl"));
        let r = parse_probe("os=Darwin\ntentacle=tentacle 0.3.2\nactive=running\nsudo=1\nac=1\n");
        assert_eq!(r.installed, Some(Version(0, 3, 2)));
        assert!(r.running && r.sudo && r.ac);
        let r = parse_probe("tentacle=\nactive=\nsudo=0\nac=0\n");
        assert_eq!(r.installed, None);
        assert!(!r.running && !r.sudo && !r.ac);
    }

    #[test]
    fn the_probe_changes_nothing() {
        let p = probe();
        for bad in ["install", "kickstart", "bootout", "rm ", "mv ", "tee", "> "] {
            assert!(!p.contains(bad), "{bad}");
        }
        // the only sudo: whether a password would be needed, and a read of the job
        assert_eq!(p.matches("sudo -n").count(), 2);
        assert!(p.contains("sudo -n true") && p.contains("sudo -n launchctl print"));
    }

    #[test]
    fn install_checks_rights_and_ownership_before_it_changes_anything() {
        let s = install(&inst());
        let call = s.find("\nhold_awake\n").unwrap();
        let power = s.find("AC Power").unwrap();
        let right = s.find("sudo -n true").unwrap();
        let owned = s.find("\ncheck_root_owned\n").unwrap();
        let stage = s.find("sudo -n mktemp -d").unwrap();
        let put = s.find("sudo -n install -o root -g wheel -m 0600").unwrap();
        let sums = s.find("shasum -a 256 -c --strict").unwrap();
        let unpack = s.find("sudo -n tar").unwrap();
        let pin = s.find("does not match the pinned hash").unwrap();
        let prev = s.find("tentacle.prev.new").unwrap();
        let run = s.rfind("\"$D/macos/install.sh\"").unwrap();
        assert!(call < power && power < right && right < owned && owned < stage);
        assert!(stage < put && put < sums && sums < unpack && unpack < pin);
        assert!(pin < prev && prev < run);
        assert!(s.contains("--attested-elsewhere"));
        assert!(s.contains("'tentacle 0.3.29'"));
        assert!(s.contains("tentacle-0.3.29-aarch64-apple-darwin.tar.gz"));
        // everything is unpacked and run from the root-owned folder
        assert!(s.contains("D=\"$S/tentacle-0.3.29-aarch64-apple-darwin/dist\""));
        assert!(s.contains("trap '' HUP PIPE"), "a cut line cannot stop it");
    }

    #[test]
    fn the_scripts_own_refusals_use_private_codes_and_the_hold_covers_the_wait() {
        let s = install(&inst());
        for c in [64, 65, 66, 67, 68, 69] {
            assert!(
                s.contains(&format!("refuse {c} ")) || (c == 67 || c == 68),
                "{c}"
            );
        }
        // battery and "could not hold the Mac awake" are told apart
        assert!(s.contains("refuse 66 'on battery"));
        assert!(s.contains("refuse 67 'could not hold"));
        for bad in ["exit 4", "exit 7", "exit 8", "quit "] {
            assert!(!s.contains(bad), "{bad}");
        }
        const { assert!(HOLD_S >= 20 * 60 + 300) }; // install limit plus the health wait
        assert!(s.contains(&format!("caffeinate -i -s -t {HOLD_S}")));
        assert!(rollback(Version(0, 3, 2)).contains(&format!("caffeinate -i -s -t {HOLD_S}")));
    }

    #[test]
    fn only_passwordless_sudo_and_no_linux_tools_are_used() {
        for (name, s) in all_scripts() {
            for line in s.lines() {
                for (i, _) in line.match_indices("sudo ") {
                    let rest = &line[i..];
                    assert!(
                        rest.starts_with("sudo -n "),
                        "{name}: a sudo without -n: {line}"
                    );
                }
            }
            for bad in ["systemctl", "sha256sum", "journalctl", "visudo", "sudoers"] {
                assert!(!s.contains(bad), "{name}: {bad} in a Mac script");
            }
        }
    }

    #[test]
    fn rollback_checks_tentacle_prev_first_and_loads_an_unloaded_job() {
        let r = rollback(Version(0, 3, 2));
        let guard = r.find("'tentacle 0.3.2' ] ||").unwrap();
        let put = r.find("mv -f").unwrap();
        let kick = r
            .find("launchctl kickstart -k system/org.flynnos.tentacle")
            .unwrap();
        assert!(guard < put && put < kick);
        assert!(r.contains("refuse 70") && r.contains("refuse 71"));
        // when the job is not loaded it is enabled and bootstrapped
        assert!(r.contains("launchctl print system/org.flynnos.tentacle"));
        assert!(r.contains("launchctl enable system/org.flynnos.tentacle"));
        assert!(r.contains(
            "launchctl bootstrap system '/Library/LaunchDaemons'/org.flynnos.tentacle.plist"
        ));
        assert!(!r.contains("reboot") && !r.contains("shutdown"));
    }

    #[test]
    fn the_hand_ticket_is_plain_true_and_decides_nothing() {
        let (s, b) = hand_ticket(
            "Mac",
            "DV-7",
            Version(0, 3, 2),
            Version(0, 3, 29),
            "no right",
            "FT-1239",
        );
        assert!(s.len() <= 80);
        assert!(b.contains("sudo bash install.sh") && b.contains("Nothing was installed"));
        assert!(b.contains("the updater does neither"));
        // what install.sh really does
        assert!(b.contains("replaces the program file") && b.contains("log job"));
        assert!(b.contains("`gh` signed in") && b.contains("--tarball"));
        assert!(!b.contains("installs the new program next to the old one"));
    }

    // ---- the shell itself ----

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mac-sh-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn every_generated_script_passes_bash_n_and_shellcheck() {
        let d = tmp("lint");
        let mut have_shellcheck = true;
        for (name, s) in all_scripts() {
            let f = d.join(format!("{name}.sh"));
            std::fs::write(&f, &s).unwrap();
            let o = Command::new("bash").arg("-n").arg(&f).output().unwrap();
            assert!(
                o.status.success(),
                "{name}: bash -n: {}",
                String::from_utf8_lossy(&o.stderr)
            );
            match Command::new("shellcheck")
                .args(["-s", "bash", "-S", "warning"])
                .arg(&f)
                .output()
            {
                Ok(o) => assert!(
                    o.status.success(),
                    "{name}: shellcheck: {}",
                    String::from_utf8_lossy(&o.stdout)
                ),
                Err(_) => have_shellcheck = false,
            }
        }
        assert!(
            // The Linux CI legs have shellcheck; a Mac may have none
            // (FT-1407). Require it only on Linux CI; `bash -n` runs everywhere.
            have_shellcheck || std::env::var_os("CI").is_none() || !cfg!(target_os = "linux"),
            "shellcheck must exist in CI"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// One stand-in program, linked under the names of the Mac tools the
    /// scripts call. What each does is set by environment variables.
    const STUB: &str = r#"#!/bin/bash
n=$(basename "$0")
echo "$n $*" >> "$STUB_LOG"
case "$n" in
  uname) case "$1" in -s) echo Darwin ;; -m) echo arm64 ;; esac ;;
  pmset)
    if [ "${STUB_BATTERY:-0}" = 1 ]; then echo "Now drawing from 'Battery Power'"; else echo "Now drawing from 'AC Power'"; fi ;;
  caffeinate) exec /bin/sleep 30 ;;
  sleep) exit 0 ;;
  sudo) [ "${STUB_NOSUDO:-0}" != 1 ] || exit 1
        shift
        exec "$@" ;;
  curl) while [ $# -gt 0 ]; do
          if [ "$1" = -o ]; then echo tarball > "$2"; fi
          shift
        done
        exit "${STUB_CURL_EXIT:-0}" ;;
  shasum) case "$*" in
            *" -c "*) exit "${STUB_SUM_EXIT:-0}" ;;
            *) echo "${STUB_PIN:-def}  $4" ;;
          esac ;;
  tar) dir=""
       while [ $# -gt 0 ]; do
         if [ "$1" = -C ]; then dir="$2"; fi
         shift
       done
       mkdir -p "$dir/$STUB_DIRNAME/dist/macos"
       printf '#!/bin/bash\nexit %s\n' "${STUB_INSTALL_EXIT:-0}" > "$dir/$STUB_DIRNAME/dist/macos/install.sh" ;;
  install) a=("$@")
           n=${#a[@]}
           cp "${a[$((n - 2))]}" "${a[$((n - 1))]}" ;;
  stat) case "$*" in
          *oslog.ndjson*)
            # the log job's file: one line more per look while STUB_GROWS
            if [ "${STUB_GROWS:-0}" = 1 ]; then echo x >> "$STUB_ROOT/grown"; fi
            echo "${STUB_MTIME:-100} $(cat "$STUB_ROOT/grown" 2>/dev/null | wc -l | tr -d ' ') 7" ;;
          *) echo "${STUB_STAT:-0 755}" ;;
        esac ;;
  launchctl) case "$1" in
               print) echo "  state = ${STUB_JOB_STATE:-running}"; exit "${STUB_JOB_PRINT_EXIT:-0}" ;;
               # the new start writes its line at once, before anything else
               # can look (STUB_HEADER)
               kickstart) if [ "${STUB_HEADER:-0}" = 1 ]; then echo x >> "$STUB_ROOT/grown"; fi
                          exit "${STUB_KICK_EXIT:-0}" ;;
             esac ;;
  pgrep) c=$(cat "$STUB_ROOT/count" 2>/dev/null || echo 0)
         if [ "$c" -lt "${STUB_PGREP_RUNS:-0}" ]; then echo $((c + 1)) > "$STUB_ROOT/count"; exit 0; fi
         exit 1 ;;
esac
exit 0
"#;

    /// Notes the "stay awake" process id for the test, from the script itself:
    /// its `kill -0` on the new hold runs before it goes on. The stand-in
    /// process cannot do it: it may not have started when the script ends, or
    /// may be killed before it writes.
    const NOTE_HOLD: &str =
        r#"kill() { [ "$1" != -0 ] || echo "$2" > "$STUB_ROOT/caf.pid"; builtin kill "$@"; }"#;

    /// A program the tests run, written by another process: a test forking on
    /// another thread can then never hold it open for writing, which would
    /// make running it fail with "text file busy".
    fn write_program(path: &std::path::Path, body: &str) {
        use std::io::Write;
        let mut sh = Command::new("sh")
            .args(["-c", r#"cat > "$1" && chmod 755 "$1""#, "sh"])
            .arg(path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = sh.stdin.take().unwrap();
        input.write_all(body.as_bytes()).unwrap();
        drop(input);
        assert!(sh.wait().unwrap().success());
    }

    struct World {
        root: PathBuf,
        env: Env,
        log: PathBuf,
    }

    fn world(tag: &str) -> World {
        let root = tmp(tag);
        let bin = root.join("bin");
        for sub in ["bin", "etc", "lx", "stage", "daemons"] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
        }
        let stub = bin.join("stub");
        write_program(&stub, STUB);
        for n in [
            "uname",
            "pmset",
            "caffeinate",
            "sudo",
            "curl",
            "shasum",
            "tar",
            "install",
            "stat",
            "launchctl",
            "pgrep",
            "sleep",
        ] {
            std::os::unix::fs::symlink(&stub, bin.join(n)).unwrap();
        }
        std::fs::write(root.join("etc/tentacle.toml"), "x").unwrap();
        for (f, v) in [("tentacle", "0.3.2"), ("tentacle.prev", "0.3.2")] {
            let p = root.join("lx").join(f);
            write_program(&p, &format!("#!/bin/bash\necho 'tentacle {v}'\n"));
        }
        World {
            env: Env {
                path_line: format!("PATH=\"{}:/usr/bin:/bin\"\n{NOTE_HOLD}", bin.display()),
                etc: root.join("etc").display().to_string(),
                libexec: root.join("lx").display().to_string(),
                stage: root.join("stage").display().to_string(),
                daemons: root.join("daemons").display().to_string(),
                oslog: root.join("oslog.ndjson").display().to_string(),
            },
            log: root.join("log"),
            root,
        }
    }

    fn run_sh(w: &World, script: &str, vars: &[(&str, &str)]) -> (i32, String) {
        let f = w.root.join("script.sh");
        std::fs::write(&f, script).unwrap();
        std::fs::write(&w.log, "").unwrap();
        let _ = std::fs::remove_file(w.root.join("grown"));
        let _ = std::fs::remove_file(w.root.join("count"));
        let _ = std::fs::remove_file(w.root.join("caf.pid"));
        let mut c = Command::new("bash");
        c.arg(&f)
            .env("STUB_LOG", &w.log)
            .env("STUB_ROOT", &w.root)
            .env("STUB_DIRNAME", "tentacle-0.3.29-aarch64-apple-darwin");
        for (k, v) in vars {
            c.env(k, v);
        }
        let o = c.output().unwrap();
        (
            o.status.code().unwrap_or(-1),
            std::fs::read_to_string(&w.log).unwrap(),
        )
    }

    /// Is the stand-in "stay awake" process of the last run still alive?
    fn hold_alive(w: &World) -> bool {
        // let the kill land
        for _ in 0..20 {
            let pid = std::fs::read_to_string(w.root.join("caf.pid")).expect("a hold was taken");
            let pid: u32 = pid.trim().parse().expect("the hold's process id");
            let alive = Command::new("kill")
                .args(["-0", &pid.to_string()])
                .output()
                .is_ok_and(|o| o.status.success());
            if !alive {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        true
    }

    fn done(w: World) {
        let _ = std::fs::remove_dir_all(&w.root);
    }

    #[test]
    fn the_install_script_gives_private_codes_and_passes_the_others_through() {
        let w = world("exits");
        let s = install_with(&w.env, &inst());
        // all well
        let (rc, log) = run_sh(&w, &s, &[]);
        assert_eq!(rc, 0, "{log}");
        assert!(log.contains("tar -C"), "{log}");
        // curl's own 7 (a Wi-Fi drop) is NOT a refusal code
        let (rc, _) = run_sh(&w, &s, &[("STUB_CURL_EXIT", "7")]);
        assert_eq!(rc, 7);
        assert!(!(EXIT_NOT_INSTALLED..=EXIT_HASH).contains(&rc));
        // the installer's own failure comes through untouched
        let (rc, _) = run_sh(&w, &s, &[("STUB_INSTALL_EXIT", "1")]);
        assert_eq!(rc, 1);
        let (rc, _) = run_sh(&w, &s, &[("STUB_SUM_EXIT", "1")]);
        assert_eq!(rc, 1);
        // the script's own refusals
        let (rc, log) = run_sh(&w, &s, &[("STUB_BATTERY", "1")]);
        assert_eq!(rc, EXIT_ON_BATTERY);
        assert!(!log.contains("curl"), "nothing was fetched on battery");
        let (rc, log) = run_sh(&w, &s, &[("STUB_NOSUDO", "1")]);
        assert_eq!(rc, EXIT_NO_RIGHT);
        assert!(!log.contains("curl"));
        let (rc, _) = run_sh(&w, &s, &[("STUB_PIN", "other")]);
        assert_eq!(rc, EXIT_HASH);
        std::fs::remove_file(w.root.join("etc/tentacle.toml")).unwrap();
        let (rc, _) = run_sh(&w, &s, &[]);
        assert_eq!(rc, EXIT_NOT_INSTALLED);
        done(w);
    }

    #[test]
    fn the_hold_is_let_go_on_every_failure_and_kept_after_a_good_install() {
        let w = world("hold");
        let s = install_with(&w.env, &inst());
        let (rc, _) = run_sh(&w, &s, &[]);
        assert_eq!(rc, 0);
        assert!(hold_alive(&w), "kept for the health check");
        let _ = Command::new("kill")
            .arg(
                std::fs::read_to_string(w.root.join("caf.pid"))
                    .unwrap()
                    .trim(),
            )
            .output();
        // a failure after the hold was taken lets go of it
        for (var, val) in [("STUB_INSTALL_EXIT", "1"), ("STUB_CURL_EXIT", "7")] {
            let (rc, _) = run_sh(&w, &s, &[(var, val)]);
            assert_ne!(rc, 0);
            assert!(!hold_alive(&w), "{var}");
        }
        // and so does "already on this version"
        write_program(
            &w.root.join("lx/tentacle"),
            "#!/bin/bash\necho 'tentacle 0.3.29'\n",
        );
        let (rc, _) = run_sh(&w, &s, &[]);
        assert_eq!(rc, 0);
        assert!(!hold_alive(&w), "already current");
        done(w);
    }

    #[test]
    fn a_folder_that_is_not_root_owned_is_refused_before_anything_is_fetched() {
        let w = world("owner");
        let s = install_with(&w.env, &inst());
        let (rc, log) = run_sh(&w, &s, &[("STUB_STAT", "501 755")]);
        assert_eq!(rc, EXIT_NOT_ROOT_OWNED, "{log}");
        assert!(!log.contains("curl") && !log.contains("mktemp"), "{log}");
        // others can write to it
        let (rc, _) = run_sh(&w, &s, &[("STUB_STAT", "0 777")]);
        assert_eq!(rc, EXIT_NOT_ROOT_OWNED);
        // the rollback checks too
        let r = rollback_with(&w.env, Version(0, 3, 2));
        let (rc, log) = run_sh(&w, &r, &[("STUB_STAT", "501 755")]);
        assert_eq!(rc, EXIT_NOT_ROOT_OWNED);
        assert!(!log.contains("launchctl"), "{log}");
        done(w);
    }

    #[test]
    fn wait_idle_waits_while_an_install_runs_and_then_goes_on() {
        let w = world("idle");
        let s = wait_idle_with(&w.env.path_line);
        let (rc, log) = run_sh(&w, &s, &[("STUB_PGREP_RUNS", "3")]);
        assert_eq!(rc, 0, "{log}");
        assert_eq!(log.matches("pgrep").count(), 4, "{log}");
        assert_eq!(log.matches("sleep 5").count(), 3, "{log}");
        let (rc, log) = run_sh(&w, &s, &[]);
        assert_eq!(rc, 0);
        assert_eq!(log.matches("pgrep").count(), 1);
        done(w);
    }

    #[test]
    fn the_old_log_job_is_saved_before_an_install_and_put_back_by_the_rollback() {
        let w = world("logjob-kept");
        let job = w.root.join("daemons/org.flynnos.tentacle-oslog.plist");
        let prev = w.root.join("lx/tentacle-oslog.prev.plist");
        std::fs::write(&job, "old job").unwrap();
        let (rc, log) = run_sh(&w, &install_with(&w.env, &inst()), &[]);
        assert_eq!(rc, 0, "{log}");
        assert_eq!(std::fs::read_to_string(&prev).unwrap(), "old job");
        // the installer put its own job there
        std::fs::write(&job, "new job").unwrap();
        let back = rollback_with(&w.env, Version(0, 3, 2));
        let (rc, log) = run_sh(&w, &back, &[]);
        assert_eq!(rc, 0, "{log}");
        assert_eq!(std::fs::read_to_string(&job).unwrap(), "old job");
        assert!(
            log.contains("launchctl bootout system/org.flynnos.tentacle-oslog"),
            "{log}"
        );
        assert!(log.contains("launchctl bootstrap system"), "{log}");
        // the Tentacle's job is restarted before the log job is touched
        let kick = log
            .find("kickstart -k system/org.flynnos.tentacle")
            .unwrap();
        assert!(kick < log.find("bootout").unwrap(), "{log}");
        // the same file: the log job is left running
        let (rc, log) = run_sh(&w, &back, &[]);
        assert_eq!(rc, 0, "{log}");
        assert!(!log.contains("tentacle-oslog"), "{log}");
        // no log job before an install: a stale copy is never put back
        std::fs::remove_file(&job).unwrap();
        let (rc, log) = run_sh(&w, &install_with(&w.env, &inst()), &[]);
        assert_eq!(rc, 0, "{log}");
        assert!(log.contains("rm -f") && log.contains("prev.plist"), "{log}");
        assert!(!prev.exists(), "{log}");
        done(w);
    }

    #[test]
    fn the_rollback_script_refuses_the_wrong_prev_and_loads_an_unloaded_job() {
        let w = world("rollback");
        let s = rollback_with(&w.env, Version(0, 3, 2));
        let (rc, log) = run_sh(&w, &s, &[]);
        assert_eq!(rc, 0, "{log}");
        assert!(log.contains("launchctl kickstart -k"), "{log}");
        assert!(!log.contains("bootstrap"));
        // not loaded: enabled and bootstrapped from the daemons folder, not kicked
        let (rc, log) = run_sh(&w, &s, &[("STUB_JOB_PRINT_EXIT", "113")]);
        assert_eq!(rc, 0, "{log}");
        assert!(log.contains("launchctl enable system/org.flynnos.tentacle"));
        assert!(log.contains("launchctl bootstrap system"));
        assert!(!log.contains("kickstart"));
        // a tentacle.prev that is not the expected version is never put back
        let s = rollback_with(&w.env, Version(0, 3, 9));
        let (rc, log) = run_sh(&w, &s, &[]);
        assert_eq!(rc, EXIT_PREV_WRONG);
        assert!(!log.contains("launchctl"), "{log}");
        std::fs::remove_file(w.root.join("lx/tentacle.prev")).unwrap();
        let (rc, _) = run_sh(&w, &rollback_with(&w.env, Version(0, 3, 2)), &[]);
        assert_eq!(rc, EXIT_NO_PREV);
        done(w);
    }

    /// FT-1863: a rollback whose restart fails still puts the old log job
    /// back, and says what did not work.
    #[test]
    fn a_failed_restart_still_puts_the_old_log_job_back() {
        let w = world("rb-kick");
        std::fs::write(w.root.join("lx/tentacle-oslog.prev.plist"), "old").unwrap();
        let s = rollback_with(&w.env, Version(0, 3, 2));
        let (rc, log) = run_sh(&w, &s, &[("STUB_KICK_EXIT", "5")]);
        assert_eq!(rc, EXIT_RESTART, "{log}");
        assert!(
            log.contains("launchctl bootstrap system")
                && log.contains("org.flynnos.tentacle-oslog.plist"),
            "{log}"
        );
    }

    /// FT-1863: the log job is loaded and writes; a quiet Mac passes.
    #[test]
    fn the_log_job_check_passes_a_quiet_mac_and_fails_a_dead_job() {
        let w = world("logjob");
        std::fs::write(w.root.join("oslog.ndjson"), "x").unwrap();
        // (what the script said, what it ran); `seed`: lines already there
        let check = |since: i64, seed: &str, vars: &[(&str, &str)]| {
            let (rc, log) = run_sh(&w, &log_check_with(&w.env, since), vars);
            assert_eq!(rc, 0, "{log}");
            std::fs::write(w.root.join("grown"), seed).unwrap();
            std::fs::write(&w.log, "").unwrap();
            let out = Command::new("bash")
                .arg(w.root.join("script.sh"))
                .env("STUB_LOG", &w.log)
                .env("STUB_ROOT", &w.root)
                .envs(vars.iter().copied())
                .output()
                .unwrap();
            (
                String::from_utf8_lossy(&out.stdout).trim().to_owned(),
                std::fs::read_to_string(&w.log).unwrap(),
            )
        };
        // busy: the file grows while it is watched, and nothing is restarted
        let (said, log) = check(-1, "", &[("STUB_GROWS", "1")]);
        assert_eq!(said, "FLEET_OSLOG=ok");
        assert!(!log.contains("kickstart"), "{log}");
        // written since the install ended
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            .to_string();
        let (said, log) = check(30, "x\n", &[("STUB_MTIME", &now)]);
        assert_eq!(said, "FLEET_OSLOG=ok");
        assert!(!log.contains("kickstart"), "{log}");
        // quiet: restarted once, and the new start's line is seen
        let (said, log) = check(30, "x\n", &[("STUB_HEADER", "1")]);
        assert_eq!(said, "FLEET_OSLOG=ok");
        assert!(log.contains("kickstart"), "{log}");
        let (said, _) = check(30, "x\n", &[]);
        assert_eq!(said, "FLEET_OSLOG=the log job writes nothing");
        let (said, _) = check(30, "", &[("STUB_JOB_STATE", "spawn scheduled")]);
        assert_eq!(said, "FLEET_OSLOG=the log job is not running");
    }

    #[test]
    fn a_second_health_answer_does_not_repeat_the_lead() {
        let why = "half done: not healthy after the install: no heartbeat";
        let more = "not healthy after the install: the log job writes nothing";
        assert_eq!(
            and_also(why, more),
            format!("{why}; the log job writes nothing")
        );
        assert_eq!(and_also("lost", more), format!("lost; {more}"));
        assert_eq!(
            and_also(why, "not healthy after the install: no heartbeat"),
            why
        );
    }
}
