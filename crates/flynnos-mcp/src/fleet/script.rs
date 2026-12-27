//! The commands the updater sends to devices. Every value that goes into a
//! command is a version, a hex hash, a target name or a slug the caller has
//! already checked; [`q`] quotes anyway.
//!
//! Nothing here can restart Home Assistant itself: the only `ha` commands are
//! `ha addons ...` for the Tentacle app, `ha store reload` and `ha backups ...`
//! (a partial backup of that one app, its check, a restore of that one app
//! with `--homeassistant=false`, and the removal of a backup this updater
//! made). A test keeps it so.

use super::release::{REPO_DEFAULT, Version};

/// What a device is, for choosing how to update it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Plain systemd Linux.
    Linux,
    /// Read-only root: `rw`, install, `ro`.
    Pikvm,
    /// The whole OS is one flake; changes go through the config.
    NixOs,
    /// A Home Assistant SSH session: the Tentacle is a Supervisor app.
    HaApp,
    /// A Mac (launchd): see `mac.rs`.
    Mac,
}

/// What `probe` found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probe {
    pub arch: String,
    pub kind: Kind,
    /// The installed Tentacle's version, when there is one.
    pub installed: Option<Version>,
    pub active: bool,
}

/// Single-quote a word for a POSIX shell.
pub fn q(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The probe: `key=value` lines, nothing that changes anything.
pub fn probe() -> String {
    r#"PATH="$PATH:/run/current-system/sw/bin:/usr/local/bin"
echo "arch=$(uname -m 2>/dev/null)"
echo "os=$(uname -s 2>/dev/null)"
[ -e /etc/NIXOS ] && echo nixos=1
if command -v rw >/dev/null 2>&1 && command -v ro >/dev/null 2>&1; then echo pikvm=1; fi
if command -v ha >/dev/null 2>&1; then echo ha=1; fi
v=$(tentacle --version 2>/dev/null | head -n 1); echo "tentacle=$v"
echo "active=$(systemctl is-active tentacle 2>/dev/null | head -n 1)"
"#
    .to_owned()
}

pub fn parse_probe(out: &str) -> Result<Probe, String> {
    let mut arch = String::new();
    let (mut nix, mut kvm, mut ha, mut mac) = (false, false, false, false);
    let mut installed = None;
    let mut active = false;
    for l in out.lines() {
        let Some((k, v)) = l.split_once('=') else {
            continue;
        };
        match k {
            "arch" => arch = v.trim().to_owned(),
            "nixos" => nix = v == "1",
            "pikvm" => kvm = v == "1",
            "ha" => ha = v == "1",
            "os" => mac = v.trim() == "Darwin",
            "tentacle" => {
                installed = v.trim().strip_prefix("tentacle ").and_then(Version::parse);
            }
            "active" => active = v.trim() == "active",
            _ => {}
        }
    }
    if arch.is_empty() {
        return Err("the probe did not say the architecture".into());
    }
    let kind = if mac {
        Kind::Mac
    } else if nix {
        Kind::NixOs
    } else if kvm {
        Kind::Pikvm
    } else if ha && installed.is_none() {
        Kind::HaApp
    } else {
        Kind::Linux
    };
    Ok(Probe {
        arch,
        kind,
        installed,
        active,
    })
}

/// A release target for `uname -m`.
pub fn target_for(arch: &str) -> Option<&'static str> {
    match arch {
        "x86_64" => Some("x86_64-unknown-linux-musl"),
        "aarch64" | "arm64" => Some("aarch64-unknown-linux-musl"),
        _ => None,
    }
}

/// What `install` needs.
pub struct Install<'a> {
    pub version: Version,
    pub target: &'a str,
    pub tar_sha: &'a str,
    pub install_sh_sha: &'a str,
    pub repo: &'a str,
}

/// PiKVM: make the root writable. `rw` and `ro` are plain scripts that
/// remount, so they need root; the path is looked up here so that sudo's own
/// PATH does not have to hold them. A failed switch stops the script, and
/// [`PIKVM_RO`] says why.
const PIKVM_RW: &str = r#"e=$(sudo -n "$(command -v rw)" 2>&1) || { rwfail=$(printf '%s\n' "$e" | { grep -v '^+' || true; } | tail -n 1); rwfail=${rwfail:-no reason given}; exit RW_EXIT; }"#;

/// What the updater looks for: the disk stayed writable after a change.
pub const RO_FAILED_LINE: &str = "ro failed: run ro by hand";

/// PiKVM: read-only again, on every exit (it goes in an EXIT trap). Its own
/// output is dropped, and a failed `rw` is said after it, so that the reason
/// is the last line the updater reads.
const PIKVM_RO: &str = r#"sudo -n "$(command -v ro)" >/dev/null 2>&1 || { echo 'ro failed: run ro by hand' >&2; rofail='; ro failed too: run ro by hand'; }; [ -z "${rwfail-}" ] || echo "rw failed ($rwfail): the root was not made writable, nothing was changed${rofail-}" >&2"#;

fn pikvm_rw() -> String {
    PIKVM_RW.replace("RW_EXIT", &RW_FAILED.to_string())
}

fn fetch_and_check(i: &Install, ro_on_exit: bool) -> String {
    let v = i.version;
    let f = v.tarball(i.target);
    let dir = format!("tentacle-{v}-{}", i.target);
    let url = format!(
        "https://github.com/{}/releases/download/{}/{}",
        i.repo,
        v.tag(),
        f
    );
    let cleanup = if ro_on_exit {
        format!("rm -rf \"$W\" || true; {PIKVM_RO}")
    } else {
        "rm -rf \"$W\"".to_owned()
    };
    let rw = if ro_on_exit {
        format!("{}\n", pikvm_rw())
    } else {
        String::new()
    };
    format!(
        r#"set -euo pipefail
PATH="$PATH:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
{lock}[ -f /etc/tentacle/tentacle.toml ] || {{ echo 'no Tentacle is installed here: not enrolling' >&2; exit 4; }}
cur=$(/usr/local/bin/tentacle --version 2>/dev/null || true)
[ "$cur" != 'tentacle {v}' ] || {{ echo 'already {v}'; exit 0; }}
W=$(mktemp -d)
cleanup() {{ {cleanup}; }}
trap cleanup EXIT
{rw}F={f}
curl -fsSL --max-time 300 -o "$W/$F" {url} || {{
  rc=$?
  [ "$rc" != 23 ] || {{ echo 'the download could not be written: is the disk full? (curl exit 23)' >&2; exit {DISK_FULL}; }}
  case "$rc" in 5|6|7|16|18|22|28|35|47|52|55|56|60|92) echo "the download did not go through (curl exit $rc)" >&2; exit {DOWNLOAD_FAILED} ;; esac
  exit "$rc"
}}
printf '%s  %s\n' {sha} "$F" > "$W/SHA256SUMS"
(cd "$W" && sha256sum -c --strict SHA256SUMS)
tar -C "$W" -xzf "$W/$F"
D="$W/{dir}/dist"
[ "$(sha256sum "$D/install.sh" | cut -d' ' -f1)" = {pin} ] || {{ echo 'install.sh does not match the pinned hash' >&2; exit 3; }}
"#,
        lock = lock_lines(INSTALL_LOCK),
        f = q(&f),
        url = q(&url),
        sha = q(i.tar_sha),
        pin = q(i.install_sh_sha),
    )
}

/// Take the install lock, or stop. A device without `flock` is the one case
/// that goes on without it.
pub fn lock_lines(lock: &str) -> String {
    format!(
        r#"if command -v flock >/dev/null 2>&1; then
  {{ exec 9>>{f}; }} 2>/dev/null || {{ echo 'the install lock cannot be opened' >&2; exit {INSTALL_BUSY}; }}
  flock -n 9 || {{ echo 'another install holds the lock' >&2; exit {INSTALL_BUSY}; }}
fi
"#,
        f = q(lock),
    )
}

/// The install's own exit status when it could not write the download.
pub const DISK_FULL: i32 = 76;

/// The install's own exit status when the lock is taken: nothing was done.
pub const INSTALL_BUSY: i32 = 77;

/// Printed by the install once `tentacle.prev` holds the version that was
/// running. Without it a failed install changed nothing, and nothing is
/// rolled back.
pub const PREV_SAVED: &str = "FLEET_PREV_SAVED";

/// The install's own exit status for a download that did not go through (the
/// network or the server, never a check of the file): nothing was changed.
pub const DOWNLOAD_FAILED: i32 = 75;

/// The install's (or rollback's) own exit status when a PiKVM's root could
/// not be made writable: nothing was changed.
pub const RW_FAILED: i32 = 78;

/// Held by the install script for as long as it runs, so that a run that lost
/// the connection can tell whether the install is over.
pub const INSTALL_LOCK: &str = "/tmp/tentacle-fleet-install.lock";

/// Printed by [`wait_idle`] and [`nix_wait_idle`] when the work is still
/// going on after the wait.
pub const BUSY: &str = "FLEET_BUSY";

/// Waits (up to seven minutes) until no fleet install holds the lock.
pub fn wait_idle() -> String {
    wait_idle_with(INSTALL_LOCK)
}

pub fn wait_idle_with(lock: &str) -> String {
    format!(
        r#"PATH="$PATH:/usr/local/bin:/usr/bin:/bin"
f={f}
n=0
if [ -f "$f" ] && command -v flock >/dev/null 2>&1; then
  while ! flock -n "$f" true 2>/dev/null; do
    [ "$n" -lt 84 ] || {{ echo {BUSY}; exit 0; }}
    sleep 5
    n=$((n + 1))
  done
fi
echo FLEET_IDLE
"#,
        f = q(lock),
    )
}

/// The same for a `nixos-rebuild` that may still run. `[n]` keeps the command
/// from matching itself.
pub fn nix_wait_idle() -> String {
    format!(
        r#"PATH="$PATH:/run/current-system/sw/bin"
n=0
while pgrep -f '[n]ixos-rebuild (switch|build)|[s]witch-to-configuration' >/dev/null 2>&1; do
  [ "$n" -lt 84 ] || {{ echo {BUSY}; exit 0; }}
  sleep 5
  n=$((n + 1))
done
echo FLEET_IDLE
"#
    )
}

/// Which system generation is current: the profile link (`system-41-link`).
pub fn nix_generation() -> String {
    format!("readlink {NIX_PROFILE}\n")
}

pub const NIX_PROFILE: &str = "/nix/var/nix/profiles/system";

pub fn parse_generation(out: &str) -> Option<u64> {
    out.trim()
        .strip_prefix("system-")?
        .strip_suffix("-link")?
        .parse()
        .ok()
}

/// The final error of a `nix` run: the last `error:` block that is not just
/// "so what depends on it failed too". Warnings and retry notes are not
/// errors. A newer Nix writes such a wrapper as `Cannot build '...'.` with
/// `Reason: 1 dependency failed.` below it; that wording is from Nix's own
/// output and has not been checked on the NixOS device here.
fn final_error(stderr: &str) -> String {
    let mut blocks: Vec<Vec<&str>> = vec![];
    for l in stderr
        .lines()
        .filter(|l| !l.trim_start().starts_with("warning:") && !l.contains("retrying"))
    {
        match blocks.last_mut() {
            Some(b) if !l.starts_with("error:") => b.push(l),
            _ => blocks.push(vec![l]),
        }
    }
    let wrapper = |b: &[&str]| {
        b[0].contains("build of ")
            || b.iter().take(3).any(|l| {
                [
                    "dependencies of derivation",
                    "dependency of derivation",
                    "dependency failed",
                    "dependencies failed",
                ]
                .iter()
                .any(|w| l.contains(w))
            })
    };
    blocks
        .iter()
        .rev()
        .find(|b| b[0].starts_with("error:") && !wrapper(b))
        .or(blocks.last())
        .map(|b| b.join("\n"))
        .unwrap_or_default()
}

/// Did a `nixos-rebuild` fail only for want of the network? Only its final
/// error says so. A hash that does not match is never that.
pub fn nix_network_failure(stderr: &str) -> bool {
    let last = final_error(stderr);
    !stderr.contains("hash mismatch")
        && [
            "unable to download",
            "cannot download",
            "Could not resolve host",
            "Couldn't resolve host",
            "Couldn't connect",
            "Failed to connect",
            "Connection timed out",
            "Timeout was reached",
            "Network is unreachable",
            "Temporary failure in name resolution",
            "SSL connect error",
            "Connection reset",
        ]
        .iter()
        .any(|m| last.contains(m))
}

/// The device's root in front of the paths [`keep_previous`] and
/// [`restore_previous`] touch. Empty on a device; a test's folder otherwise.
const ROOT: &str = "";

/// The programs an update replaces (`tentacle-act` only where someone
/// installed it).
const PROGRAMS: &str = "usr/local/bin/tentacle usr/libexec/tentacle-act";
const ACT: &str = "usr/libexec/tentacle-act";
/// The units it replaces, and the one only a PiKVM has.
const UNITS: &str = "etc/systemd/system/tentacle.service etc/systemd/system/tentacle-act@.service etc/systemd/system/tentacle-act.socket etc/systemd/system/docker-events-proxy.socket etc/systemd/system/docker-events-proxy.service";
const PIKVM_DROPIN: &str = "etc/systemd/system/tentacle.service.d/pikvm.conf";

fn units(pikvm: bool) -> String {
    if pikvm {
        format!("{UNITS} {PIKVM_DROPIN}")
    } else {
        UNITS.to_owned()
    }
}

/// Replace `$3` by `$2` (mode `$1`) in one step: a copy beside it, synced,
/// then `mv`.
const PUT: &str = r#"put() {
  { sudo -n install -m "$1" "$2" "$3.new" && sudo -n sync "$3.new" && sudo -n mv -f "$3.new" "$3" && sudo -n sync "$(dirname "$3")"; } || { sudo -n rm -f "$3.new"; return 1; }
  if command -v restorecon >/dev/null 2>&1; then sudo -n restorecon "$3" || true; fi
}
"#;

/// Before an install: keep what it will replace as `FILE.prev`, and drop the
/// `.prev` of a file that is not there. The units and `tentacle-act` of an
/// install that did not finish are not taken for the running version's (install.sh notes that in
/// `install-unfinished`). Nothing is announced unless every copy was made.
pub fn keep_previous(root: &str, pikvm: bool) -> String {
    let units = units(pikvm);
    format!(
        r#"R={root}
{PUT}keep() {{
  if [ -f "$2" ]; then put "$1" "$2" "$2.prev"; else sudo -n rm -f "$2.prev"; fi
}}
if [ -x "$R/usr/local/bin/tentacle" ]; then
  keep 0755 "$R/usr/local/bin/tentacle" || {{ echo 'the running Tentacle could not be copied: is the disk full?' >&2; exit {DISK_FULL}; }}
  note="$R/etc/tentacle/install-unfinished"
  if [ ! -f "$note" ] || [ "$("$R/usr/local/bin/tentacle" --version 2>/dev/null | head -n 1)" = "tentacle $(cat "$note")" ]; then
    keep 0755 "$R/{ACT}" || {{ echo 'tentacle-act could not be copied: is the disk full?' >&2; exit {DISK_FULL}; }}
    for u in {units}; do
      keep 0644 "$R/$u" || {{ echo 'the unit could not be copied: is the disk full?' >&2; exit {DISK_FULL}; }}
    done
  fi
  echo {PREV_SAVED}
fi
"#,
        root = q(root),
    )
}

/// Put the `.prev` files back, each in one step and only where it differs,
/// units first and the programs last. An update made before units were kept
/// left none: then only the program goes back.
pub fn restore_previous(root: &str, pikvm: bool) -> String {
    let units = units(pikvm);
    format!(
        r#"R={root}
{PUT}back() {{
  [ -f "$2.prev" ] || return 0
  cmp -s "$2.prev" "$2" || put "$1" "$2.prev" "$2"
}}
for u in {units}; do back 0644 "$R/$u"; done
for p in {PROGRAMS}; do back 0755 "$R/$p"; done
sudo -n rm -f "$R/etc/tentacle/install-unfinished"
"#,
        root = q(root),
    )
}

/// Install on plain systemd Linux (`pikvm = false`) or a read-only-root
/// PiKVM (`pikvm = true`: `rw` first, and `ro` again on every exit).
pub fn install(i: &Install, pikvm: bool) -> String {
    let mut s = fetch_and_check(i, pikvm);
    s.push_str(&keep_previous(ROOT, pikvm));
    s.push_str(
        r#"cd /etc/tentacle
args=(--tarball "$W/$F" --sums "$W/SHA256SUMS" --attested-elsewhere)
[ ! -f /etc/tentacle/tentacle.toml ] || args+=(--config /etc/tentacle/tentacle.toml)
[ ! -f /etc/tentacle/kora.pub ] || args+=(--kora-pub /etc/tentacle/kora.pub)
"#,
    );
    if pikvm {
        s.push_str("sudo -n bash \"$D/install.sh\" --pikvm \"${args[@]}\"\n");
    } else {
        s.push_str("sudo -n bash \"$D/install.sh\" \"${args[@]}\"\n");
    }
    s.push_str("sudo -n systemctl restart tentacle\n");
    s
}

/// What the device says about its Tentacle now: `active=` and `version=`.
pub fn health() -> String {
    r#"PATH="$PATH:/run/current-system/sw/bin:/usr/local/bin"
echo "active=$(systemctl is-active tentacle 2>/dev/null | head -n 1)"
echo "version=$(tentacle --version 2>/dev/null | head -n 1 | sed 's/^tentacle //')"
"#
    .to_owned()
}

pub struct Health {
    pub active: bool,
    pub version: Option<Version>,
}

pub fn parse_health(out: &str) -> Health {
    let mut h = Health {
        active: false,
        version: None,
    };
    for l in out.lines() {
        if let Some(v) = l.strip_prefix("active=") {
            h.active = v.trim() == "active";
        } else if let Some(v) = l.strip_prefix("version=") {
            h.version = Version::parse(v.trim());
        }
    }
    h
}

/// Put `tentacle.prev` and the units' `.prev` back and restart (PiKVM: inside `rw` ... `ro`). It
/// refuses (exit 6) unless `tentacle.prev` is exactly `expect`, the version
/// that was running before the install: an older file left from some other
/// update is never put over a working binary.
pub fn rollback(pikvm: bool, expect: Version) -> String {
    rollback_in(ROOT, pikvm, expect)
}

fn rollback_in(root: &str, pikvm: bool, expect: Version) -> String {
    // the trap first: `rw` may make one file system writable and then fail
    let rw = if pikvm {
        format!(
            "ro_again() {{ {PIKVM_RO}; }}\ntrap ro_again EXIT\n{}\n",
            pikvm_rw()
        )
    } else {
        String::new()
    };
    let planned = PLANNED_ROLLBACK;
    format!(
        r#"set -euo pipefail
PATH="$PATH:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
[ -x {root}/usr/local/bin/tentacle.prev ] || {{ echo 'no tentacle.prev to go back to' >&2; exit 5; }}
[ "$({root}/usr/local/bin/tentacle.prev --version 2>/dev/null | head -n 1)" = 'tentacle {expect}' ] || {{ echo 'tentacle.prev is not {expect}: not restoring it' >&2; exit 6; }}
{rw}{planned}{restore}sudo -n systemctl daemon-reload
sudo -n systemctl reset-failed tentacle 2>/dev/null || true
sudo -n systemctl restart tentacle
"#,
        restore = restore_previous(root, pikvm),
    )
}

/// Planned work on the device (FT-1367): the rollback says so for ten
/// minutes, with an end that always comes, in the root-owned file the
/// Tentacle reads, so the stop and start it makes is not taken for a fault.
/// Best effort: if it cannot be written the rollback goes on.
const PLANNED_ROLLBACK: &str = "n=$(date +%s); printf 'tentacle-planned/1\\nwho=fleet-updater\\nwhat=rollback\\nunits=tentacle.service\\nstart=%s\\nend=%s\\n' \"$n\" \"$((n + 600))\" | sudo -n tee /run/tentacle-planned.new > /dev/null && sudo -n chmod 0644 /run/tentacle-planned.new && sudo -n mv -f /run/tentacle-planned.new /run/tentacle-planned || true\n";

/// Where the Tentacle reads the planned-work marker on the device.
pub const LINUX_MARKER: &str = "/run/tentacle-planned";
/// The same on a Mac, which has no `/run`.
pub const MACOS_MARKER: &str = "/var/run/tentacle-planned";

/// The work is over (FT-1435): bring the end of the device's marker forward to
/// `settle_s` seconds from now. A marker is never made and never made longer;
/// none there is nothing to do.
pub fn end_marker(marker: &str, settle_s: u32) -> String {
    format!(
        r#"PATH="$PATH:/run/current-system/sw/bin:/usr/bin:/bin"
f={f}
[ -f "$f" ] || exit 0
e=$(($(date +%s) + {settle_s}))
old=$(sed -n 's/^end=\([0-9][0-9]*\)$/\1/p' "$f" | head -n 1)
[ -n "$old" ] && [ "$old" -gt "$e" ] || exit 0
sed "s/^end=.*/end=$e/" "$f" | sudo -n tee "$f.end" > /dev/null && sudo -n chmod 0644 "$f.end" && sudo -n mv -f "$f.end" "$f" || true
"#,
        f = q(marker),
    )
}

/// The newest lines of the Tentacle's journal, for the ticket.
pub fn logs() -> String {
    "sudo -n journalctl -u tentacle -n 60 --no-pager 2>&1 | tail -n 60 || true\n".to_owned()
}

// ---- NixOS (Falcon): everything goes through /etc/nixos ----

/// Where the flake is.
pub const NIXOS_DIR: &str = "/etc/nixos";

/// Empty output: the config repo has no uncommitted changes. Anything else is
/// Flynn's own half-finished edit and is never rebuilt.
pub fn nix_dirty() -> String {
    format!(
        "PATH=\"$PATH:/run/current-system/sw/bin\"\nsudo -n git -C {d} status --porcelain -- . ':(exclude)tentacle-pin.json'\n",
        d = NIXOS_DIR
    )
}

/// The pin file: the version and the sha256 of each release tarball, which
/// `pkgs.fetchurl` checks. Nothing else in the config changes.
pub fn nix_pin_json(v: Version, x86_sha: &str, aarch64_sha: &str, repo: &str) -> String {
    format!(
        "{{\n  \"version\": \"{v}\",\n  \"repo\": \"{repo}\",\n  \"x86_64-linux\": {{ \"sha256\": \"{x86_sha}\" }},\n  \"aarch64-linux\": {{ \"sha256\": \"{aarch64_sha}\" }}\n}}\n"
    )
}

/// Write the pin (the old one is kept for `git checkout`).
pub fn nix_write_pin(json: &str) -> String {
    format!(
        "set -euo pipefail\nsudo -n tee {d}/tentacle-pin.json > /dev/null <<'FLYNNOS_PIN_END'\n{json}FLYNNOS_PIN_END\n",
        d = NIXOS_DIR
    )
}

fn nix_flake(host: &str) -> String {
    format!("{NIXOS_DIR}#{host}")
}

/// Build without switching: a wrong hash or a bad config fails here and
/// changes nothing on the machine.
pub fn nix_build(host: &str) -> String {
    format!(
        "set -euo pipefail\nPATH=\"$PATH:/run/current-system/sw/bin\"\nsudo -n nixos-rebuild build --flake {}\n",
        q(&nix_flake(host))
    )
}

/// Switch: atomic, a new generation.
pub fn nix_switch(host: &str) -> String {
    format!(
        "set -euo pipefail\nPATH=\"$PATH:/run/current-system/sw/bin\"\nsudo -n nixos-rebuild switch --flake {}\n",
        q(&nix_flake(host))
    )
}

/// Back to exactly generation `good` and the committed pin. The pin file is
/// put back on every exit, also when the switch back fails.
pub fn nix_rollback(good: u64) -> String {
    format!(
        "set -uo pipefail\nPATH=\"$PATH:/run/current-system/sw/bin\"\nrc=0\n{{ sudo -n nix-env -p {p} --switch-generation {good} && sudo -n {p}/bin/switch-to-configuration switch; }} || rc=$?\nsudo -n git -C {d} checkout -- tentacle-pin.json || {{ echo 'the pin file could not be put back' >&2; [ \"$rc\" != 0 ] || rc=7; }}\nexit \"$rc\"\n",
        p = NIX_PROFILE,
        d = NIXOS_DIR
    )
}

/// Healthy: commit the pin to the local config repo.
pub fn nix_commit(v: Version) -> String {
    format!(
        "set -euo pipefail\nsudo -n git -C {d} add tentacle-pin.json\nsudo -n git -C {d} -c user.name=tentacle-fleet -c user.email=tentacle-fleet@localhost commit -q -m {m} -- tentacle-pin.json\n",
        d = NIXOS_DIR,
        m = q(&format!(
            "tentacle {v}: pin the attested release (tentacle-fleet)"
        ))
    )
}

/// The flake's host name, from the device list name (lower case, letters,
/// digits and `-` only).
pub fn nix_host(name: &str) -> Option<String> {
    let h = name.to_ascii_lowercase();
    (!h.is_empty()
        && h.len() <= 40
        && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && h.as_bytes()[0].is_ascii_alphanumeric())
    .then_some(h)
}

// ---- Home Assistant app ----

/// The app's slug suffix: the store prefixes the repository's hash.
pub const HA_SLUG_SUFFIX: &str = "_flynnos_tentacle";

/// Run a `ha ... --raw-json` command and keep only what the updater reads,
/// with `jq` on the device, so that a long answer is not cut on the way. A
/// failed command, an answer of another shape, or no `jq` there: the answer
/// is passed on as it is.
fn ha_filtered(cmd: &str, filter: &str) -> String {
    format!(
        "f=$(mktemp) || exit 1\ntrap 'rm -f \"$f\"' EXIT\n{cmd} > \"$f\" || {{ rc=$?; cat \"$f\"; exit \"$rc\"; }}\njq -c {f} \"$f\" 2>/dev/null || cat \"$f\"\n",
        f = q(filter)
    )
}

pub fn ha_reload_and_list() -> String {
    format!(
        "ha store reload >/dev/null 2>&1 || true\n{}",
        ha_filtered(
            "ha addons --raw-json",
            r#"if (.data.addons | type) == "array" then {result, data: {addons: [.data.addons[] | {slug}]}} else . end"#
        )
    )
}

/// One app's record: its versions and state. Never its options.
pub fn ha_info(slug: &str) -> String {
    ha_filtered(
        &format!("ha addons info {} --raw-json", q(slug)),
        r#"if (.data | type) == "object" then {result, data: (.data | {version, version_latest, update_available, state})} else . end"#,
    )
}

/// A slug as the Supervisor makes them: letters, digits and `_`.
pub fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.ends_with(HA_SLUG_SUFFIX)
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// The registry the app images are on, and who owns them.
const HA_IMAGE_OWNER: &str = "plotnode-field-robotics";

/// Ask the registry (anonymously, read-only) whether the app image for
/// `version` exists, for this device's architecture. Prints one line,
/// `FLYNNOS_IMAGE <http code>` (`000` when the registry or its token could
/// not be reached). `version` must pass [`valid_version`].
pub fn ha_image_check(version: &str) -> String {
    if !valid_version(version) {
        return "echo \"FLYNNOS_IMAGE 000\"\n".to_owned();
    }
    format!(
        r#"case "$(uname -m)" in aarch64|arm64) a=aarch64;; x86_64|amd64) a=amd64;; *) echo "FLYNNOS_IMAGE 000"; exit 0;; esac
r="{HA_IMAGE_OWNER}/$a-addon-tentacle"
t=$(curl -fsS --max-time 20 "https://ghcr.io/token?scope=repository:$r:pull" 2>/dev/null | sed -n 's/.*"token":"\([^"]*\)".*/\1/p')
c=$(curl -sS --max-time 20 -o /dev/null -w '%{{http_code}}' -I -H "Authorization: Bearer $t" -H 'Accept: application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.list.v2+json, application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.v2+json' "https://ghcr.io/v2/$r/manifests/{version}" 2>/dev/null)
echo "FLYNNOS_IMAGE ${{c:-000}}"
"#
    )
}

/// The http code in the output of [`ha_image_check`].
pub fn image_status(stdout: &str) -> Option<u16> {
    stdout
        .lines()
        .find_map(|l| l.trim().strip_prefix("FLYNNOS_IMAGE "))
        .and_then(|c| c.trim().parse().ok())
}

/// Is version `a` newer than `b`? Numeric by dotted part; anything that is
/// not a number sorts as 0.
pub fn version_gt(a: &str, b: &str) -> bool {
    let k = |v: &str| -> Vec<u64> { v.split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    k(a) > k(b)
}

/// Update the app to the store's version (the Supervisor restarts it).
pub fn ha_update(slug: &str) -> String {
    format!("ha addons update {}\n", q(slug))
}

/// Printed by [`ha_options`] when it sent nothing.
pub const OPTIONS_SKIPPED: &str = "FLEET_OPTIONS_SKIPPED";

/// Set the app's options again, so the new version checks them against its
/// own schema. Read and sent in one command on the device: the values never
/// leave it (what the `device` tool returns is masked, and a masked value
/// sent back would overwrite the real one) and nothing prints them. Only a
/// JSON object with something in it is sent; without `jq`, or when the
/// options cannot be read, the step is left out and says so.
pub fn ha_options(slug: &str) -> String {
    format!(
        r#"(set -o pipefail) 2>/dev/null && set -o pipefail
skip() {{ echo {OPTIONS_SKIPPED}; exit 0; }}
command -v jq >/dev/null 2>&1 || skip
o=$(ha addons info {s} --raw-json 2>/dev/null | jq -ce 'select((.data.options | type) == "object" and (.data.options | length) > 0) | {{options: .data.options}}' 2>/dev/null) || skip
[ -n "$o" ] || skip
printf '%s' "$o" | curl -fsS -o /dev/null -X POST -H "Authorization: Bearer $SUPERVISOR_TOKEN" -H 'Content-Type: application/json' --data-binary @- http://supervisor/addons/{slug}/options
"#,
        s = q(slug)
    )
}

pub fn ha_restart(slug: &str) -> String {
    format!("ha addons restart {}\n", q(slug))
}

/// A version as the app store writes it: short, and only the characters that
/// are safe in a name and in a shell word.
pub fn valid_version(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 20
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// A backup's slug as the Supervisor makes it: lower-case hex (8 characters
/// today; a few more are accepted).
pub fn valid_backup_slug(s: &str) -> bool {
    (8..=32).contains(&s.len()) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_nonce(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The exact name of a backup this updater makes: `tentacle-fleet app update
/// <from> to <to> <32 hex>`. The random part is why no backup of anyone else
/// carries it by accident. `None` when a part is not usable (no backup is
/// made then).
pub fn ha_backup_name(from: &str, to: &str, nonce: &str) -> Option<String> {
    (valid_version(from) && valid_version(to) && is_nonce(nonce))
        .then(|| format!("tentacle-fleet app update {from} to {to} {nonce}"))
}

/// Is this exactly the name pattern of [`ha_backup_name`]?
pub fn is_fleet_backup_name(name: &str) -> bool {
    let w: Vec<&str> = name.split(' ').collect();
    w.len() == 7
        && w[..3] == ["tentacle-fleet", "app", "update"]
        && valid_version(w[3])
        && w[4] == "to"
        && valid_version(w[5])
        && is_nonce(w[6])
}

/// A partial backup of this one app (never Home Assistant itself or any
/// folder). The Supervisor prints `{"result":"ok","data":{"slug":...}}`.
pub fn ha_backup_new(app: &str, name: &str) -> String {
    format!(
        "ha backups new --app {} --name {} --raw-json\n",
        q(app),
        q(name)
    )
}

/// What one backup holds: read back to confirm it exists before an update.
pub fn ha_backup_info(backup: &str) -> String {
    format!("ha backups info {} --raw-json\n", q(backup))
}

/// The updater's own backups among those the Supervisor has (read only).
pub fn ha_backup_list() -> String {
    ha_filtered(
        "ha backups --raw-json",
        r#"if (.data.backups | type) == "array" then {result, data: {backups: [.data.backups[] | select((.name | tostring) | startswith("tentacle-fleet app update ")) | {slug, name, type, content}]}} else . end"#,
    )
}

/// Put this one app back from a backup. `--app` makes it a partial restore
/// and `--homeassistant=false` says so in words: Home Assistant core is not
/// restored and not restarted. The Supervisor installs the app version the
/// backup holds when it differs from the installed one.
pub fn ha_backup_restore(backup: &str, app: &str) -> String {
    format!(
        "ha backups restore {} --app {} --homeassistant=false --raw-json\n",
        q(backup),
        q(app)
    )
}

/// Delete one backup. Only ever given a slug this updater made and checked.
pub fn ha_backup_remove(backup: &str) -> String {
    format!("ha backups remove {} --raw-json\n", q(backup))
}

/// The repository the release URL names.
pub fn repo_default() -> &'static str {
    REPO_DEFAULT
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inst() -> Install<'static> {
        Install {
            version: Version(0, 3, 22),
            target: "aarch64-unknown-linux-musl",
            tar_sha: "abc",
            install_sh_sha: "def",
            repo: "o/r",
        }
    }

    /// Run a script with stand-ins for `ha` (prints `answer`) and `curl`
    /// (keeps what it was sent), and the real `jq`.
    fn with_stubs(tag: &str, script: &str, answer: &str) -> (String, Option<String>) {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("fleet-sh-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("answer"), answer).unwrap();
        let stubs = [
            ("ha", format!("cat '{}/answer'", d.display())),
            ("curl", format!("cat > '{}/sent'", d.display())),
        ];
        for (name, body) in stubs {
            let p = d.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = format!("{}:{}", d.display(), std::env::var("PATH").unwrap());
        let o = std::process::Command::new("bash")
            .args(["-c", script])
            .env("PATH", path)
            .output()
            .unwrap();
        assert!(o.status.success(), "{o:?}");
        let sent = std::fs::read_to_string(d.join("sent")).ok();
        let _ = std::fs::remove_dir_all(&d);
        (String::from_utf8(o.stdout).unwrap(), sent)
    }

    #[test]
    fn the_options_go_back_exactly_as_they_were_and_are_never_printed() {
        let dash = "-----";
        let pem = format!(
            "{dash}BEGIN {k}{dash}\nc3ludGhldGlj\n{dash}END {k}{dash}",
            k = "PRIVATE KEY"
        );
        let options = serde_json::json!({"kora_ca_cert": pem, "quiet_ssh_sources": ["a'b $x"]});
        let answer =
            serde_json::json!({"result":"ok","data":{"version":"0.1.8","options":options}});
        let (printed, sent) = with_stubs(
            "options",
            &ha_options("abc_flynnos_tentacle"),
            &answer.to_string(),
        );
        assert_eq!(printed, "");
        let sent: serde_json::Value = serde_json::from_str(&sent.expect("a POST")).unwrap();
        assert_eq!(sent, serde_json::json!({ "options": options }));
        // nothing that is a non-empty object is ever sent, and it says so
        for (i, answer) in [
            r#"{"result":"error"}"#,
            r#"{"data":{"options":{}}}"#,
            r#"{"data":{"options":[1]}}"#,
            r#"{"data":{"options":null}}"#,
            "not json",
            "",
        ]
        .iter()
        .enumerate()
        {
            let (printed, sent) = with_stubs(
                &format!("no-options-{i}"),
                &ha_options("abc_flynnos_tentacle"),
                answer,
            );
            assert_eq!(sent, None, "{answer}");
            assert_eq!(printed.trim(), OPTIONS_SKIPPED, "{answer}");
        }
    }

    #[test]
    fn a_long_backup_list_is_cut_down_on_the_device_and_still_holds_ours() {
        let n = "0123456789abcdef0123456789abcdef";
        let ours = ha_backup_name("0.1.7", "0.1.8", n).unwrap();
        let mut backups: Vec<serde_json::Value> = (0..200)
            .map(|i| {
                serde_json::json!({"slug": format!("a{i:07x}"), "name": format!("Full backup {i}"),
                    "type": "full", "content": {"homeassistant": true, "folders": [], "addons": []}})
            })
            .collect();
        backups.insert(
            0,
            serde_json::json!({"slug":"b0000001","name":ours,"type":"partial","content":{}}),
        );
        let answer = serde_json::json!({"result":"ok","data":{"backups":backups}}).to_string();
        assert!(answer.len() > 20_000);
        let (printed, _) = with_stubs("list", &ha_backup_list(), &answer);
        assert!(printed.len() < 1000, "{}", printed.len());
        let got: serde_json::Value = serde_json::from_str(&printed).unwrap();
        assert_eq!(got["data"]["backups"].as_array().unwrap().len(), 1);
        assert_eq!(got["data"]["backups"][0]["name"], ours.as_str());
        // an answer of another shape is passed on, never turned into "none"
        let (printed, _) = with_stubs("list-error", &ha_backup_list(), r#"{"result":"error"}"#);
        assert_eq!(printed.trim(), r#"{"result":"error"}"#);
    }

    #[test]
    fn a_failed_download_has_its_own_status_and_the_install_holds_the_lock() {
        let s = install(&inst(), false);
        assert!(s.contains("5|6|7|") && s.contains("exit 75"));
        assert!(s.find(INSTALL_LOCK).unwrap() < s.find("curl -fsSL").unwrap());
        assert!(wait_idle().contains(INSTALL_LOCK));
        assert_eq!(parse_generation("system-41-link\n"), Some(41));
        assert_eq!(parse_generation("/nix/store/x"), None);
        assert!(nix_network_failure("error: unable to download 'x'"));
        // a retry warning earlier in the tail is not the error
        assert!(!nix_network_failure(
            "warning: unable to download 'x': Could not resolve host; retrying in 1 ms\nerror: builder for 'y.drv' failed with exit code 1\nerror: 1 dependencies of derivation 'z' failed to build"
        ));
        // a download that failed inside a builder is still the network
        assert!(nix_network_failure(
            "error: builder for 'y.drv' failed; last log lines:\n  > error: cannot download x from any mirror\nerror: 1 dependencies of derivation 'z' failed to build"
        ));
        assert!(install(&inst(), false).contains("exit 76"));
        // the same with a newer Nix's wrapper, and the older one
        let cause = "error: Cannot build '/nix/store/x-src.drv'.\n       Reason: builder failed with exit code 1.\n       > curl: (6) Could not resolve host: example.invalid\n       > error: cannot download x from any mirror\n";
        for wrap in [
            "error: Cannot build '/nix/store/y.drv'.\n       Reason: 1 dependency failed.\n       Output paths:\n         /nix/store/y",
            "error: Cannot build '/nix/store/y.drv'. Reason: 2 dependencies failed.",
            "error: 1 dependencies of derivation '/nix/store/y.drv' failed to build",
        ] {
            assert!(nix_network_failure(&format!("{cause}{wrap}")), "{wrap}");
            assert!(
                !nix_network_failure(&format!(
                    "error: Cannot build '/nix/store/x.drv'.\n       Reason: builder failed with exit code 2.\n{wrap}"
                )),
                "{wrap}"
            );
        }
        assert!(!nix_network_failure("hash mismatch; unable to download"));
        assert!(!nix_network_failure("error: syntax error"));
    }

    fn sh_stubs(tag: &str, stubs: &[(&str, &str)]) -> (std::path::PathBuf, String) {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("fleet-lock-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for (name, body) in stubs {
            let p = d.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = format!("{}:{}", d.display(), std::env::var("PATH").unwrap());
        (d, path)
    }

    fn sh(script: &str, path: &str) -> (Option<i32>, String) {
        let o = std::process::Command::new("bash")
            .args(["-c", script])
            .env("PATH", path)
            .output()
            .unwrap();
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stdout).trim().to_owned(),
        )
    }

    /// The real lock: held by another shell, then let go. Linux has `flock`.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_install_lock_is_waited_on_and_never_shared() {
        use std::io::{BufRead, Write};
        use std::process::{Command, Stdio};
        let (d, path) = sh_stubs("held", &[("sleep", "exit 0")]);
        let lock = d.join("lock");
        let lock = lock.to_str().unwrap();
        // no lock file yet: nothing is running
        assert_eq!(sh(&wait_idle_with(lock), &path).1, "FLEET_IDLE");
        let mut holder = Command::new("bash")
            .args([
                "-c",
                &format!("exec 9>>{}; flock 9; echo held; read x", q(lock)),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = String::new();
        std::io::BufReader::new(holder.stdout.take().unwrap())
            .read_line(&mut said)
            .unwrap();
        assert_eq!(said.trim(), "held");
        assert_eq!(sh(&wait_idle_with(lock), &path).1, BUSY);
        let install = format!("set -euo pipefail\n{}echo went-on", lock_lines(lock));
        assert_eq!(sh(&install, &path).0, Some(INSTALL_BUSY));
        holder.stdin.take().unwrap().write_all(b"\n").unwrap();
        holder.wait().unwrap();
        assert_eq!(sh(&wait_idle_with(lock), &path).1, "FLEET_IDLE");
        assert_eq!(sh(&install, &path), (Some(0), "went-on".into()));
        // a lock that cannot be opened stops the install too
        let shut = format!(
            "set -euo pipefail\n{}echo went-on",
            lock_lines(d.to_str().unwrap())
        );
        assert_eq!(sh(&shut, &path).0, Some(INSTALL_BUSY));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_running_switch_is_waited_for_and_then_reported_busy() {
        // pgrep finds it for as long as the file `runs` says
        let (d, path) = sh_stubs("nix", &[("sleep", "exit 0"), ("pgrep", "true")]);
        assert_eq!(sh(&nix_wait_idle(), &path).1, BUSY);
        std::fs::write(d.join("pgrep"), "#!/bin/sh\nexit 1\n").unwrap();
        assert_eq!(sh(&nix_wait_idle(), &path).1, "FLEET_IDLE");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn probe_picks_the_kind() {
        let p = parse_probe("arch=x86_64\ntentacle=tentacle 0.3.21\nactive=active\n").unwrap();
        assert_eq!(p.kind, Kind::Linux);
        assert_eq!(p.installed, Some(Version(0, 3, 21)));
        assert!(p.active);
        let p = parse_probe("arch=aarch64\npikvm=1\ntentacle=tentacle 0.3.20\n").unwrap();
        assert_eq!(p.kind, Kind::Pikvm);
        let p = parse_probe("arch=x86_64\nnixos=1\npikvm=1\n").unwrap();
        assert_eq!(p.kind, Kind::NixOs);
        let p = parse_probe("arch=aarch64\nha=1\ntentacle=\nactive=\n").unwrap();
        assert_eq!(p.kind, Kind::HaApp);
        let p = parse_probe("arch=arm64\nos=Darwin\ntentacle=\nactive=\n").unwrap();
        assert_eq!(p.kind, Kind::Mac);
        let p = parse_probe("arch=x86_64\nos=Linux\ntentacle=tentacle 0.3.21\n").unwrap();
        assert_eq!(p.kind, Kind::Linux);
        assert!(parse_probe("tentacle=x").is_err());
        assert_eq!(target_for("armv7l"), None);
    }

    #[test]
    fn install_checks_before_it_installs() {
        let s = install(&inst(), false);
        let sums = s.find("sha256sum -c --strict").unwrap();
        let pin = s.find("does not match the pinned hash").unwrap();
        let run = s.find("sudo -n bash \"$D/install.sh\"").unwrap();
        let prev = s.find("keep 0755").unwrap();
        assert!(sums < pin && pin < prev && prev < run);
        assert!(s.contains("--attested-elsewhere"));
        assert!(s.contains("'tentacle 0.3.22'"));
        assert!(!s.contains("pikvm"));
    }

    #[test]
    fn pikvm_goes_rw_and_always_back_to_ro() {
        let s = install(&inst(), true);
        assert!(s.contains("trap cleanup EXIT"));
        assert!(s.contains("sudo -n \"$(command -v ro)\""));
        assert!(s.contains("--pikvm"));
        let rw = s.find(&pikvm_rw()).unwrap();
        let trap = s.find("trap cleanup EXIT").unwrap();
        assert!(trap < rw, "the ro trap is set before rw");
        let r = rollback(true, Version(0, 3, 21));
        assert!(r.contains(&format!("trap ro_again EXIT\n{}\n", pikvm_rw())));
        assert!(!rollback(false, Version(0, 3, 21)).contains("rw"));
    }

    #[test]
    fn a_pikvm_goes_back_to_ro_even_when_cleaning_up_fails() {
        let s = install(&inst(), true);
        let cleanup = s.lines().find(|l| l.starts_with("cleanup() {")).unwrap();
        let mark = std::env::temp_dir().join(format!("fleet-went-ro-{}", std::process::id()));
        let _ = std::fs::remove_file(&mark);
        let run = format!(
            "set -euo pipefail\nsudo() {{ shift; \"$@\"; }}\nrm() {{ return 1; }}\nro() {{ : > '{}'; }}\nW=/nonexistent\n{cleanup}\ntrap cleanup EXIT\nfalse\n",
            mark.display()
        );
        let o = std::process::Command::new("bash")
            .args(["-c", &run])
            .output()
            .unwrap();
        assert!(mark.exists(), "{o:?}");
        let _ = std::fs::remove_file(&mark);
    }

    /// A pretend PiKVM in a folder: `rw` and `ro` refuse unless they are run
    /// through `sudo`, and `sudo` runs nothing else that is outside the
    /// folder.
    #[cfg(target_os = "linux")]
    struct Pikvm(std::path::PathBuf);

    #[cfg(target_os = "linux")]
    impl Pikvm {
        fn new(name: &str) -> Pikvm {
            let d = std::env::temp_dir().join(format!("fleet-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            for p in [
                "stubs",
                "usr/local/bin",
                "etc/tentacle",
                "etc/systemd/system",
            ] {
                std::fs::create_dir_all(d.join(p)).unwrap();
            }
            let dir = d.to_string_lossy().into_owned();
            let p = Pikvm(d);
            p.stub(
                "stubs/sudo",
                &format!(
                    r#"shift
case "$1" in
  */rw|*/ro) AS_ROOT=1 exec "$@" ;;
  bash) echo installed >> '{dir}/log'; exit 0 ;;
  systemctl) exit 0 ;;
esac
case "$*" in *'{dir}'*) exec "$@" ;; esac
exit 0"#
                ),
            );
            p.stub(
                "stubs/rw",
                &format!(
                    r#"[ "${{AS_ROOT-}}" = 1 ] || {{ echo 'mount: /: must be superuser' >&2; exit 32; }}
echo '+ mount -o remount,rw /' >&2
[ ! -f '{dir}/rw-fails' ] || {{ echo 'mount: /: the disk says no' >&2; exit 32; }}
echo rw > '{dir}/root-is'"#
                ),
            );
            p.stub(
                "stubs/ro",
                &format!(
                    r#"[ "${{AS_ROOT-}}" = 1 ] || {{ echo 'mount: /: must be superuser' >&2; exit 32; }}
echo '+ mount -o remount,ro /' >&2
echo ro > '{dir}/root-is'"#
                ),
            );
            p.stub("stubs/curl", r#": > "$5""#);
            p.stub(
                "stubs/sha256sum",
                &format!(r#"[ "$1" = -c ] || echo '{}  -'"#, inst().install_sh_sha),
            );
            p.stub(
                "stubs/tar",
                &format!(
                    r#"mkdir -p "$2/tentacle-{}-{}/dist""#,
                    inst().version,
                    inst().target
                ),
            );
            p
        }

        fn stub(&self, path: &str, body: &str) {
            use std::os::unix::fs::PermissionsExt;
            let f = self.0.join(path);
            std::fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn read(&self, path: &str) -> String {
            std::fs::read_to_string(self.0.join(path)).unwrap_or_default()
        }

        fn run(&self, script: &str) -> std::process::Output {
            let path = format!(
                "{}:{}",
                self.0.join("stubs").display(),
                std::env::var("PATH").unwrap()
            );
            std::process::Command::new("bash")
                .args(["-c", script])
                .env("PATH", path)
                .env_remove("AS_ROOT")
                .output()
                .unwrap()
        }

        /// The install script, with the device's folders inside this one.
        fn install(&self) -> std::process::Output {
            let d = self.0.to_string_lossy();
            std::fs::write(self.0.join("etc/tentacle/tentacle.toml"), "").unwrap();
            let s = install(&inst(), true)
                .replace("/etc/tentacle", &format!("{d}/etc/tentacle"))
                .replace(
                    "/usr/local/bin/tentacle",
                    &format!("{d}/usr/local/bin/tentacle"),
                )
                .replace(INSTALL_LOCK, &format!("{d}/lock"));
            self.run(&s)
        }
    }

    #[cfg(target_os = "linux")]
    fn last_line(o: &std::process::Output) -> String {
        String::from_utf8_lossy(&o.stderr)
            .lines()
            .last()
            .unwrap_or("")
            .to_owned()
    }

    /// FT-1860: `rw` and `ro` need root on a PiKVM.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_pikvm_install_switches_the_root_as_root_and_ends_read_only() {
        let p = Pikvm::new("pikvm-install");
        let o = p.install();
        assert!(o.status.success(), "{o:?}");
        assert_eq!(p.read("log"), "installed\n");
        assert_eq!(p.read("root-is"), "ro\n");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_pikvm_whose_rw_fails_is_left_as_it_was_and_says_why() {
        let p = Pikvm::new("pikvm-rw-fails");
        p.stub("rw-fails", "");
        let o = p.install();
        assert_eq!(o.status.code(), Some(RW_FAILED), "{o:?}");
        assert_eq!(p.read("log"), "", "nothing was installed");
        assert!(!String::from_utf8_lossy(&o.stdout).contains(PREV_SAVED));
        assert_eq!(p.read("root-is"), "ro\n");
        assert_eq!(
            last_line(&o),
            "rw failed (mount: /: the disk says no): the root was not made writable, nothing was changed"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_pikvm_rollback_switches_the_root_as_root() {
        for fails in [false, true] {
            let p = Pikvm::new(&format!("pikvm-back-{fails}"));
            p.stub("usr/local/bin/tentacle", "echo 'tentacle 0.3.22'");
            p.stub("usr/local/bin/tentacle.prev", "echo 'tentacle 0.3.21'");
            if fails {
                p.stub("rw-fails", "");
            }
            let o = p.run(&rollback_in(
                &p.0.to_string_lossy(),
                true,
                Version(0, 3, 21),
            ));
            assert_eq!(p.read("root-is"), "ro\n", "{o:?}");
            let now = p.read("usr/local/bin/tentacle");
            if fails {
                assert_eq!(o.status.code(), Some(RW_FAILED), "{o:?}");
                assert!(now.contains("0.3.22"), "{now}");
                assert!(last_line(&o).contains("nothing was changed"), "{o:?}");
            } else {
                assert!(o.status.success(), "{o:?}");
                assert!(now.contains("0.3.21"), "{now}");
            }
        }
    }

    #[test]
    fn the_prev_copy_is_announced_and_rollback_checks_it() {
        let s = install(&inst(), false);
        let copy = s.find("keep 0755 \"$R/usr/local/bin/tentacle\"").unwrap();
        let act = s.find("keep 0755 \"$R/usr/libexec/tentacle-act\"").unwrap();
        let said = s.find("echo FLEET_PREV_SAVED").unwrap();
        let run = s.find("sudo -n bash \"$D/install.sh\"").unwrap();
        assert!(copy < act && act < said && said < run);
        assert!(PREV_SAVED == "FLEET_PREV_SAVED");
        for pikvm in [false, true] {
            let r = rollback(pikvm, Version(0, 3, 21));
            let guard = r.find("'tentacle 0.3.21' ] ||").unwrap();
            let put = r.find("back 0755 \"$R/$p\"").unwrap();
            let reload = r.find("systemctl daemon-reload").unwrap();
            let restart = r.find("systemctl restart tentacle").unwrap();
            assert!(put < reload && reload < restart);
            assert!(guard < put, "the version check comes first");
            assert!(r.contains("exit 6"));
            if pikvm {
                assert!(
                    guard < r.find(&pikvm_rw()).unwrap(),
                    "no rw for a refused rollback"
                );
            }
        }
    }

    /// FT-1575: every file is replaced by a new one (never rewritten), units
    /// go back with the program, and an install that stopped half way does not
    /// take its own units for the old ones.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_previous_program_and_units_are_kept_and_put_back_in_one_step_each() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let d = std::env::temp_dir().join(format!("fleet-prev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for p in [
            "usr/local/bin",
            "etc/systemd/system/tentacle.service.d",
            "etc/tentacle",
        ] {
            std::fs::create_dir_all(d.join(p)).unwrap();
        }
        let bin = d.join("usr/local/bin/tentacle");
        let unit = d.join("etc/systemd/system/tentacle.service");
        let dropin = d.join("etc/systemd/system/tentacle.service.d/pikvm.conf");
        let read = |p: &std::path::Path| std::fs::read_to_string(p).unwrap();
        let program = |v: &str| {
            std::fs::write(&bin, format!("#!/bin/sh\necho 'tentacle {v}'\n")).unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let run = |s: &str| {
            let s = format!("set -euo pipefail\nsudo() {{ shift; \"$@\"; }}\n{s}");
            let o = std::process::Command::new("bash")
                .args(["-c", &s])
                .output()
                .unwrap();
            assert!(o.status.success(), "{o:?}");
            String::from_utf8(o.stdout).unwrap()
        };
        let root = d.to_string_lossy().into_owned();
        program("0.3.1");
        std::fs::write(&unit, "old unit").unwrap();
        std::fs::write(&dropin, "old dropin").unwrap();
        // left from long ago: there is no such program now, so it goes
        std::fs::create_dir_all(d.join("usr/libexec")).unwrap();
        std::fs::write(d.join("usr/libexec/tentacle-act.prev"), "stale").unwrap();
        assert_eq!(run(&keep_previous(&root, true)).trim(), PREV_SAVED);
        assert!(!d.join("usr/libexec/tentacle-act.prev").exists());

        // the install puts the units in, and stops before the program
        std::fs::write(d.join("etc/tentacle/install-unfinished"), "0.3.2\n").unwrap();
        std::fs::write(&unit, "bad unit").unwrap();
        std::fs::write(&dropin, "bad dropin").unwrap();
        run(&keep_previous(&root, true));
        assert_eq!(
            read(&d.join("etc/systemd/system/tentacle.service.prev")),
            "old unit"
        );

        program("0.3.2");
        std::fs::write(d.join("etc/tentacle/install-unfinished"), "0.3.3\n").unwrap();
        let held = std::fs::File::open(&unit).unwrap();
        let ino = std::fs::metadata(&bin).unwrap().ino();
        run(&restore_previous(&root, true));
        assert_eq!(read(&unit), "old unit");
        assert_eq!(read(&dropin), "old dropin");
        assert!(read(&bin).contains("0.3.1"));
        assert_eq!(
            std::io::read_to_string(held).unwrap(),
            "bad unit",
            "not rewritten"
        );
        assert_ne!(std::fs::metadata(&bin).unwrap().ino(), ino);
        assert!(!d.join("etc/tentacle/install-unfinished").exists());

        // an update by an updater that kept no units: only the program goes back
        std::fs::remove_file(d.join("etc/systemd/system/tentacle.service.prev")).unwrap();
        program("0.3.2");
        std::fs::write(&unit, "new unit").unwrap();
        run(&restore_previous(&root, true));
        assert_eq!(read(&unit), "new unit");
        assert!(read(&bin).contains("0.3.1"));
        let left = |p: &str| {
            std::fs::read_dir(d.join(p))
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().ends_with(".new"))
        };
        assert!(!left("usr/local/bin") && !left("etc/systemd/system"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The whole rollback, run: a `tentacle.prev` that is not the version
    /// from before the install changes no file at all (#983).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_stale_prev_changes_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("fleet-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("usr/local/bin")).unwrap();
        std::fs::create_dir_all(d.join("etc/systemd/system")).unwrap();
        let write = |p: &str, text: &str| {
            std::fs::write(d.join(p), text).unwrap();
            std::fs::set_permissions(d.join(p), std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let files = [
            (
                "usr/local/bin/tentacle",
                "#!/bin/sh\necho 'tentacle 0.3.22'\n",
            ),
            (
                "usr/local/bin/tentacle.prev",
                "#!/bin/sh\necho 'tentacle 0.3.10'\n",
            ),
            ("etc/systemd/system/tentacle.service", "new unit"),
            ("etc/systemd/system/tentacle.service.prev", "stale unit"),
        ];
        for (p, text) in files {
            write(p, text);
        }
        let s = rollback_in(&d.to_string_lossy(), false, Version(0, 3, 21));
        let s = format!("sudo() {{ shift; \"$@\"; }}\nsystemctl() {{ :; }}\n{s}");
        let o = std::process::Command::new("bash")
            .args(["-c", &s])
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(6), "{o:?}");
        for (p, text) in files {
            assert_eq!(std::fs::read_to_string(d.join(p)).unwrap(), text, "{p}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The power going off after any step of a rollback leaves whole files
    /// and `tentacle.prev` in place, and running it again finishes it.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_interrupted_rollback_is_finished_by_running_it_again() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("fleet-cut-{}", std::process::id()));
        let files = [
            "usr/local/bin/tentacle",
            "usr/libexec/tentacle-act",
            "etc/systemd/system/tentacle.service",
            "etc/systemd/system/tentacle-act@.service",
        ];
        let text = |p: &str, v: &str| format!("#!/bin/sh\necho 'tentacle {v}'\n# {p}\n");
        let script = rollback_in(&d.to_string_lossy(), false, Version(0, 3, 1));
        let run = |steps: u32| {
            let s = format!(
                "cut=0\nsudo() {{ shift; cut=$((cut+1)); [ $cut -le {steps} ] || exit 9; \"$@\"; }}\nsystemctl() {{ :; }}\n{script}"
            );
            std::process::Command::new("bash")
                .args(["-c", &s])
                .output()
                .unwrap()
                .status
                .success()
        };
        let read = |p: &str| std::fs::read_to_string(d.join(p)).unwrap();
        let mut finished = false;
        for steps in 0..100 {
            let _ = std::fs::remove_dir_all(&d);
            for p in files {
                for (path, v) in [(p.to_owned(), "0.3.2"), (format!("{p}.prev"), "0.3.1")] {
                    let full = d.join(&path);
                    std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                    std::fs::write(&full, text(p, v)).unwrap();
                    std::fs::set_permissions(&full, std::fs::Permissions::from_mode(0o755))
                        .unwrap();
                }
            }
            let done = run(steps);
            for p in files {
                let now = read(p);
                assert!(
                    now == text(p, "0.3.1") || now == text(p, "0.3.2"),
                    "{steps}: {p}"
                );
                assert_eq!(read(&format!("{p}.prev")), text(p, "0.3.1"), "{steps}: {p}");
            }
            assert!(run(1000), "{steps}: again");
            for p in files {
                assert_eq!(read(p), text(p, "0.3.1"), "{steps}: {p}");
            }
            if done {
                finished = true;
                break;
            }
        }
        assert!(finished);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn backups_are_partial_one_app_and_restore_leaves_core_alone() {
        let n = "0123456789abcdef0123456789abcdef";
        let name = ha_backup_name("0.1.7", "0.1.11", n).unwrap();
        assert_eq!(
            name,
            format!("tentacle-fleet app update 0.1.7 to 0.1.11 {n}")
        );
        assert!(is_fleet_backup_name(&name));
        let new = ha_backup_new("a1b2c3d4_flynnos_tentacle", &name);
        assert!(new.contains("--app 'a1b2c3d4_flynnos_tentacle'"));
        assert!(!new.contains("--folders") && !new.contains("homeassistant"));
        let r = ha_backup_restore("0123abcd", "a1b2c3d4_flynnos_tentacle");
        assert!(r.contains("--app 'a1b2c3d4_flynnos_tentacle'"));
        assert!(r.contains("--homeassistant=false"));
        assert!(!r.contains("--folders"));
    }

    #[test]
    fn only_the_exact_backup_name_and_slug_shapes_pass() {
        let n = "0123456789abcdef0123456789abcdef";
        assert!(ha_backup_name("0.1.7; reboot", "0.1.8", n).is_none());
        assert!(ha_backup_name("0.1.7", "0.1.8", "unavailable").is_none());
        assert!(ha_backup_name("0.1.7", "0.1.8", &n.to_uppercase()).is_none());
        for bad in [
            "Full backup 2026-12-14 before SSH work",
            "Home Assistant Core 2026.12.0",
            "tentacle-fleet app update 0.1.7 to 0.1.8",
            "tentacle-fleet app update 0.1.7 to 0.1.8 0123",
            "tentacle-fleet app update 0.1.7 to 0.1.8 0123456789abcdef0123456789abcdef x",
            "x tentacle-fleet app update 0.1.7 to 0.1.8 0123456789abcdef0123456789abcdef",
            "tentacle-fleet app update 0.1.7 into 0.1.8 0123456789abcdef0123456789abcdef",
        ] {
            assert!(!is_fleet_backup_name(bad), "{bad}");
        }
        assert!(valid_backup_slug("5d940e09"));
        for bad in [
            "",
            "5d940e0",
            "5D940E09",
            "5d940e09;x",
            "../5d940e09",
            "5d940e0g",
        ] {
            assert!(!valid_backup_slug(bad), "{bad}");
        }
    }

    #[test]
    fn quoting_holds() {
        assert_eq!(q("a'b"), "'a'\\''b'");
    }

    #[test]
    fn nothing_here_restarts_home_assistant() {
        let all = [
            ha_reload_and_list(),
            ha_info("abc_flynnos_tentacle"),
            ha_update("abc_flynnos_tentacle"),
            ha_options("abc_flynnos_tentacle"),
            ha_restart("abc_flynnos_tentacle"),
            ha_backup_new("abc_flynnos_tentacle", "n"),
            ha_backup_info("0123abcd"),
            ha_backup_list(),
            ha_backup_restore("0123abcd", "abc_flynnos_tentacle"),
            ha_backup_remove("0123abcd"),
        ]
        .join("\n");
        for bad in ["ha core", "ha supervisor", "ha host", "ha os", "reboot"] {
            assert!(!all.contains(bad), "{bad}");
        }
        // Home Assistant is only ever named to say it is NOT restored
        assert!(
            !all.replace("--homeassistant=false", "")
                .contains("homeassistant")
        );
        for line in all.lines().filter(|l| l.starts_with("ha ")) {
            assert!(
                line.starts_with("ha addons")
                    || line.starts_with("ha store reload")
                    || line.starts_with("ha backups"),
                "{line}"
            );
        }
        assert!(valid_slug("a1b2c3d4_flynnos_tentacle"));
        assert!(!valid_slug("x; reboot_flynnos_tentacle"));
        assert!(!valid_slug("core_ssh"));
    }

    /// FT-1419: the token sed once had an empty replacement (so the registry
    /// always answered 401). Run the very sed the script carries on a sample
    /// token answer, and check the whole script parses.
    #[test]
    fn the_image_check_reads_the_token_and_is_valid_shell() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let s = ha_image_check("0.1.8");
        assert!(s.contains("manifests/0.1.8"));
        let sed = s
            .split("| sed -n '")
            .nth(1)
            .and_then(|r| r.split("' )").next().or_else(|| r.split('\'').next()))
            .unwrap();
        let sed = sed.split('\'').next().unwrap();
        let mut c = Command::new("sed")
            .args(["-n", sed])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin
            .take()
            .unwrap()
            .write_all(br#"{"token":"abc123","expires_in":300}"#)
            .unwrap();
        let o = c.wait_with_output().unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "abc123", "{sed}");
        // the whole script parses, and an unusable version never reaches a shell
        let f = std::env::temp_dir().join(format!("image-check-{}.sh", std::process::id()));
        std::fs::write(&f, &s).unwrap();
        let o = Command::new("bash").arg("-n").arg(&f).output().unwrap();
        let _ = std::fs::remove_file(&f);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        assert!(!ha_image_check("0.1.8; reboot").contains("reboot"));
        assert_eq!(image_status("x\nFLYNNOS_IMAGE 401\n"), Some(401));
        assert_eq!(image_status("nothing"), None);
        assert!(version_gt("0.1.10", "0.1.9") && !version_gt("0.1.8", "0.1.8"));
    }

    #[test]
    fn nixos_steps_are_in_the_config_not_imperative() {
        let p = nix_pin_json(Version(0, 3, 22), &"a".repeat(64), &"b".repeat(64), "o/r");
        assert!(p.contains("\"version\": \"0.3.22\""));
        assert!(nix_write_pin(&p).contains("tentacle-pin.json"));
        assert!(nix_build("falcon").contains("nixos-rebuild build --flake '/etc/nixos#falcon'"));
        assert!(nix_switch("falcon").contains("nixos-rebuild switch --flake"));
        let r = nix_rollback(41);
        assert!(r.contains("--switch-generation 41 ") && !r.contains("--rollback"));
        assert!(r.contains("checkout -- tentacle-pin.json"));
        // the checkout runs even when the rollback fails: no `set -e`
        assert!(!r.contains("set -e") && r.contains("|| rc=$?"));
        assert!(nix_dirty().contains("exclude)tentacle-pin.json"));
        assert!(nix_commit(Version(0, 3, 22)).contains("commit"));
        assert_eq!(nix_host("Falcon").as_deref(), Some("falcon"));
        assert_eq!(nix_host("a b"), None);
        assert_eq!(nix_host("-x"), None);
    }

    #[test]
    fn a_rollback_says_it_is_planned_work_with_an_end_and_goes_on_without_it() {
        for pikvm in [false, true] {
            let r = rollback(pikvm, Version(0, 3, 21));
            assert!(r.contains("what=rollback") && r.contains("end=%s"));
            // written by root, in a file the Tentacle reads, before the restart
            let note = r.find("tentacle-planned").unwrap();
            let restart = r.find("systemctl restart tentacle").unwrap();
            assert!(note < restart);
            // a note that cannot be written never stops the rollback
            assert!(r.contains("|| true"));
            // ten minutes, no more
            assert!(r.contains("n + 600"));
        }
    }

    #[test]
    fn ending_a_marker_only_brings_its_end_forward() {
        use std::process::Command;
        let d = std::env::temp_dir().join(format!("end-marker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("tentacle-planned");
        let run = |path: &std::path::Path| {
            let s = end_marker(&path.to_string_lossy(), 180);
            let s = format!("sudo() {{ shift; \"$@\"; }}\n{s}");
            assert!(
                Command::new("sh")
                    .arg("-c")
                    .arg(&s)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        // its temp file is not the installer's `$f.new`
        assert!(!end_marker("/x", 1).contains("$f.new"));
        // no marker: none is made
        run(&f);
        assert!(!f.exists());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let text = |end: i64| {
            format!(
                "tentacle-planned/1\nwho=install\nwhat=update\nunits=tentacle.service\nstart={}\nend={end}\n",
                now - 60
            )
        };
        std::fs::write(&f, text(now + 600)).unwrap();
        run(&f);
        let w = kora_core::planned::Window::parse(&std::fs::read_to_string(&f).unwrap()).unwrap();
        let end = w.end_ms / 1000;
        assert!((now + 180..now + 300).contains(&end), "{end} {now}");
        assert_eq!(w.what, "update");
        // one that ends sooner is left as it is
        std::fs::write(&f, text(now + 30)).unwrap();
        run(&f);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), text(now + 30));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_rollback_writer_leaves_a_window_the_planner_believes() {
        use std::process::Command;
        let d = std::env::temp_dir().join(format!("rollback-planned-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let body = PLANNED_ROLLBACK.replace("/run/", "$D/");
        let st = Command::new("sh")
            .arg("-c")
            .arg(format!("sudo() {{ shift; \"$@\"; }}\n{body}"))
            .env("D", &d)
            .status()
            .unwrap();
        assert!(st.success());
        let text = std::fs::read_to_string(d.join("tentacle-planned")).unwrap();
        let w = kora_core::planned::Window::parse(&text).unwrap();
        assert_eq!(
            (w.what.as_str(), w.who.as_str()),
            ("rollback", "fleet-updater")
        );
        assert_eq!(w.units, vec!["tentacle.service".to_string()]);
        assert_eq!(w.end_ms - w.start_ms, 600_000);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1, "no leftovers");
        let _ = std::fs::remove_dir_all(&d);
    }
}
