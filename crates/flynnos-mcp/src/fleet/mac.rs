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
//!   to the file at the tag are checked on ARCADE; the Mac checks the sums
//!   again and the pinned installer hash before anything runs);
//! - ARCADE is the canary first (the rollout order is unchanged);
//! - a health check: the job is running, the program says the new version and
//!   Kora has a fresh heartbeat from it;
//! - the old program is kept as `tentacle.prev` and put back when the new one
//!   is not healthy; the rollout is halted and a ticket filed.
//!
//! Rights: only `sudo -n` (no password) is ever used, exactly like the Linux
//! devices. If the login has no such right, nothing is changed: the device is
//! "waiting" with a plain ticket for Flynn. No rule is ever added.
//!
//! Sleep: a Mac that does not answer is "waiting" (not a failure). Before it
//! changes anything the install takes a time-limited "stay awake" hold
//! (`caffeinate`) and refuses to start on battery, where closing the lid
//! would sleep it half way. The hold lasts ten minutes, which covers the
//! health check, and then lets go by itself.

use super::release::Version;
use super::rollout::{Ctx, Dev, Outcome, RunErr, already, clean, run, ticket_failure};
use super::script::{self, Kind};
use super::state::Pending;

/// Where the program is on a Mac.
pub const PROGRAM: &str = "/usr/local/libexec/flynnos/tentacle";
/// The launchd job.
pub const JOB: &str = "system/org.flynnos.tentacle";

/// Exit codes of the install script that mean "nothing was changed here".
pub const EXIT_NOT_INSTALLED: i32 = 4;
pub const EXIT_NO_RIGHT: i32 = 7;
pub const EXIT_ON_BATTERY: i32 = 8;

/// System tools first, so a login's own PATH can never put another `sudo`,
/// `shasum` or `launchctl` in front of the real ones.
const PATH_LINE: &str = "PATH=\"/usr/bin:/bin:/usr/sbin:/sbin:/usr/local/bin:/opt/homebrew/bin\"";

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
echo "active=$(launchctl print {JOB} 2>/dev/null | sed -n 's/^[[:space:]]*state = //p' | head -n 1)"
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
st=$(launchctl print {JOB} 2>/dev/null | sed -n 's/^[[:space:]]*state = //p' | head -n 1)
if [ "$st" = running ]; then echo active=active; else echo "active=$st"; fi
echo "version=$({PROGRAM} --version 2>/dev/null | head -n 1 | sed 's/^tentacle //')"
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

/// Printed once `tentacle.prev` holds the version that was running. Without
/// it a failed install changed nothing and nothing is rolled back.
pub use super::script::PREV_SAVED;

/// The "stay awake" hold: ten minutes, on mains power only, then it lets go.
const STAY_AWAKE: &str = r#"caffeinate -i -s -t 600 >/dev/null 2>&1 &
CAF=$!
quit() { kill "$CAF" 2>/dev/null || true; exit "$1"; }
kill -0 "$CAF" 2>/dev/null || { echo 'could not hold the Mac awake' >&2; exit 8; }
"#;

pub fn install(i: &MacInstall) -> String {
    let v = i.version;
    let f = v.tarball(i.target);
    let dir = format!("tentacle-{v}-{}", i.target);
    let url = format!(
        "https://github.com/{}/releases/download/{}/{}",
        i.repo,
        v.tag(),
        f
    );
    format!(
        r#"set -euo pipefail
{PATH_LINE}
[ "$(uname -s)" = Darwin ] && [ "$(uname -m)" = arm64 ] || {{ echo 'not an Apple Silicon Mac' >&2; exit 4; }}
[ -f /etc/tentacle/tentacle.toml ] || {{ echo 'no Tentacle is installed here: not enrolling' >&2; exit 4; }}
{STAY_AWAKE}pmset -g batt | head -n 1 | grep -q 'AC Power' || {{ echo 'on battery: not updating a Mac that may sleep half way' >&2; quit 8; }}
sudo -n true >/dev/null 2>&1 || {{ echo 'the updater login has no admin right without a password here' >&2; quit 7; }}
cur=$({PROGRAM} --version 2>/dev/null || true)
[ "$cur" != 'tentacle {v}' ] || {{ echo 'already {v}'; quit 0; }}
W=$(mktemp -d)
trap 'rm -rf "$W"' EXIT
F={f}
curl -fsSL --max-time 300 -o "$W/$F" {url}
printf '%s  %s\n' {sha} "$F" > "$W/SHA256SUMS"
(cd "$W" && shasum -a 256 -c --strict SHA256SUMS)
tar -C "$W" -xzf "$W/$F"
D="$W/{dir}/dist"
[ "$(shasum -a 256 "$D/macos/install.sh" | cut -d' ' -f1)" = {pin} ] || {{ echo 'the Mac install.sh does not match the pinned hash' >&2; exit 3; }}
L=/usr/local/libexec/flynnos
if [ -x "$L/tentacle" ]; then
  sudo -n install -o root -g wheel -m 0755 "$L/tentacle" "$L/tentacle.prev.new"
  sudo -n mv -f "$L/tentacle.prev.new" "$L/tentacle.prev"
  echo FLEET_PREV_SAVED
fi
args=(--tarball "$W/$F" --sums "$W/SHA256SUMS" --attested-elsewhere --config /etc/tentacle/tentacle.toml)
[ ! -f /etc/tentacle/kora.pub ] || args+=(--kora-pub /etc/tentacle/kora.pub)
sudo -n bash "$D/macos/install.sh" "${{args[@]}}"
"#,
        f = script::q(&f),
        url = script::q(&url),
        sha = script::q(i.tar_sha),
        pin = script::q(i.install_sh_sha),
    )
}

/// Put `tentacle.prev` back and restart the job. It refuses (exit 6) unless
/// `tentacle.prev` is exactly `expect`, the version that ran before the
/// install, and (exit 5) when there is none.
pub fn rollback(expect: Version) -> String {
    format!(
        r#"set -euo pipefail
{PATH_LINE}
{STAY_AWAKE}L=/usr/local/libexec/flynnos
[ -x "$L/tentacle.prev" ] || {{ echo 'no tentacle.prev to go back to' >&2; quit 5; }}
[ "$("$L/tentacle.prev" --version 2>/dev/null | head -n 1)" = 'tentacle {expect}' ] || {{ echo 'tentacle.prev is not {expect}: not restoring it' >&2; quit 6; }}
sudo -n install -o root -g wheel -m 0755 "$L/tentacle.prev" "$L/tentacle.new"
sudo -n mv -f "$L/tentacle.new" "$L/tentacle"
sudo -n launchctl kickstart -k {JOB}
"#
    )
}

/// The newest lines of the Tentacle's own error file, for the ticket.
pub fn logs() -> String {
    format!(
        "{PATH_LINE}\nsudo -n tail -n 60 /var/log/org.flynnos.tentacle.err 2>&1 | tail -n 60 || true\n"
    )
}

/// The plain ticket for a Mac the updater cannot change by itself.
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
        "tentacle-fleet did not change {name} ({id}): {why}\n\nThe Tentacle there is {have}; the release is {to}. Nothing was installed, moved or restarted, and no rule was added.\n\nYour choices (the updater does neither):\n1. Update it once by hand. In your own login on that Mac, from a copy of the release's macos folder, run `sudo bash install.sh`. It asks for your password once, installs the new program next to the old one, keeps the config and the key, and restarts only the Tentacle. It allows nothing later: the next release needs the same again.\n2. Let the updater's login use admin rights without a password on this Mac, as the other devices already do. That is one line in a sudoers file and lets that login run any command as admin without asking, so it is a bigger step than 1.\n\nParent: {epic}."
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

fn file_hand_ticket(cx: &mut Ctx, d: &Dev, have: Version, why: &str) {
    let (subject, body) = hand_ticket(&d.name, &d.id, have, cx.v.version, why, &cx.cfg.epic);
    let key = format!("tentacle-update-hand-{}-{}", cx.v.version, d.id);
    let _ = cx.flynn.file_ticket(&key, &subject, &body);
}

pub(super) fn mac_flow(cx: &mut Ctx, d: &Dev) -> Outcome {
    cx.mac = true;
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
        if !cx.cfg.dry_run {
            file_hand_ticket(cx, d, have, why);
        }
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
    let script = install(&MacInstall {
        version: cx.v.version,
        target: super::release::MAC_TARGET,
        tar_sha: &pin.sha,
        install_sh_sha: &pin.install_sh,
        repo: &cx.cfg.repo,
    });
    if let Err(e) = cx.state.set_pending(
        &d.id,
        &Pending {
            target: cx.v.version,
            prev: have,
            pikvm: false,
            mac: true,
        },
    ) {
        return Outcome::Unreachable(format!("cannot record the install start: {e}"));
    }
    let started = cx.clock.now_ms();
    let res = run(
        cx,
        d,
        &script,
        &format!("tentacle update to {}", cx.v.version),
        20,
    );
    let (why, prev_saved) = match res {
        Err(RunErr::Off(m)) => {
            // went to sleep or away mid-install: the pending record stays and
            // the next contact checks it and puts the old program back if needed
            return Outcome::Waiting(format!(
                "went to sleep or away during the install ({}); checked and put back if needed at the next contact",
                clean(&m, 80)
            ));
        }
        Err(RunErr::Other(m)) => (
            Some(format!(
                "the install command did not finish: {}",
                clean(&m, 120)
            )),
            true,
        ),
        Ok(o) if !o.ok() => {
            if matches!(o.exit, EXIT_NOT_INSTALLED | EXIT_NO_RIGHT | EXIT_ON_BATTERY)
                && !o.stdout.contains(PREV_SAVED)
            {
                // refused before anything changed: not a failure
                cx.state.clear_pending(&d.id);
                let line = clean(o.stderr.lines().last().unwrap_or(""), 160);
                if o.exit == EXIT_NO_RIGHT {
                    file_hand_ticket(cx, d, have, "the updater's login lost its admin right");
                }
                return Outcome::Waiting(format!(
                    "not started (exit {}): {line}; nothing was changed",
                    o.exit
                ));
            }
            (
                Some(format!(
                    "install exit {}: {}",
                    o.exit,
                    clean(o.stderr.lines().last().unwrap_or(""), 160)
                )),
                o.stdout.contains(PREV_SAVED),
            )
        }
        Ok(_) => (None, true),
    };
    let why = match why {
        Some(w) => Some(w),
        None => super::rollout::check_health(cx, d, Some(started), false).err(),
    };
    let Some(why) = why else {
        cx.state.clear_pending(&d.id);
        return Outcome::Updated(have.to_string());
    };
    // asleep or away while it was being checked: waiting, not a failure. The
    // pending record stays, so the next contact settles it either way.
    if let Err(RunErr::Off(m)) = run(
        cx,
        d,
        &health(),
        "tentacle update: is the Mac still there",
        2,
    ) {
        return Outcome::Waiting(format!(
            "asleep or away while it was being checked ({}); settled at the next contact",
            clean(&m, 80)
        ));
    }
    if !prev_saved {
        cx.state.clear_pending(&d.id);
        let note = "nothing was changed on the device; no rollback";
        ticket_failure(cx, d, &why, note);
        return Outcome::Failed(format!("{why}; {note}"));
    }
    let note = super::rollout::restore_std(cx, d, false, have);
    ticket_failure(cx, d, &why, &note);
    Outcome::Failed(format!("{why}; {note}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inst() -> MacInstall<'static> {
        MacInstall {
            version: Version(0, 3, 29),
            target: "aarch64-apple-darwin",
            tar_sha: "abc",
            install_sh_sha: "def",
            repo: "o/r",
        }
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
        // the only sudo is the question whether a password would be needed
        assert_eq!(p.matches("sudo -n").count(), 1);
        assert!(p.contains("sudo -n true"));
    }

    #[test]
    fn install_holds_the_mac_awake_and_checks_rights_before_it_changes_anything() {
        let s = install(&inst());
        let awake = s.find("caffeinate -i -s -t 600").unwrap();
        let power = s.find("AC Power").unwrap();
        let right = s.find("sudo -n true").unwrap();
        let sums = s.find("shasum -a 256 -c --strict").unwrap();
        let pin = s.find("does not match the pinned hash").unwrap();
        let prev = s.find("tentacle.prev.new").unwrap();
        let said = s.find("echo FLEET_PREV_SAVED").unwrap();
        let run = s.find("sudo -n bash \"$D/macos/install.sh\"").unwrap();
        assert!(awake < power && power < right && right < sums);
        assert!(sums < pin && pin < prev && prev < said && said < run);
        assert!(s.contains("--attested-elsewhere"));
        assert!(s.contains("'tentacle 0.3.29'"));
        assert!(s.contains("tentacle-0.3.29-aarch64-apple-darwin.tar.gz"));
    }

    #[test]
    fn only_passwordless_sudo_and_no_linux_tools_are_used() {
        let all = [
            install(&inst()),
            rollback(Version(0, 3, 2)),
            logs(),
            probe(),
            health(),
        ];
        for s in &all {
            for line in s.lines() {
                for (i, _) in line.match_indices("sudo ") {
                    let rest = &line[i..];
                    assert!(rest.starts_with("sudo -n "), "a sudo without -n: {line}");
                }
            }
            for bad in ["systemctl", "sha256sum", "journalctl", "visudo", "sudoers"] {
                assert!(!s.contains(bad), "{bad} in a Mac script");
            }
        }
    }

    #[test]
    fn rollback_checks_tentacle_prev_first_and_restarts_only_the_tentacle() {
        let r = rollback(Version(0, 3, 2));
        let guard = r.find("'tentacle 0.3.2' ] ||").unwrap();
        let put = r.find("mv -f").unwrap();
        let kick = r
            .find("launchctl kickstart -k system/org.flynnos.tentacle")
            .unwrap();
        assert!(guard < put && put < kick);
        assert!(r.contains("quit 6") && r.contains("quit 5"));
        assert!(!r.contains("reboot") && !r.contains("shutdown"));
    }

    #[test]
    fn the_hand_ticket_is_plain_and_decides_nothing() {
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
    }
}
