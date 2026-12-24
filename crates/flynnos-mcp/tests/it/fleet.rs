//! The Tentacle fleet updater (FT-1239) against fakes: devices, FlynnOS, GitHub
//! and the clock are all synthetic; nothing leaves the process.

use flynnos_mcp::fleet::release::{Github, sha256_hex};
use flynnos_mcp::fleet::rollout::{
    Clock, Config, Dev, Flynn, Hb, Out, Outcome, Question, Report, RunErr, run_once,
};
use flynnos_mcp::fleet::state::{HaAttempt, State};
use std::cell::{Cell, RefCell};
use std::path::Path;

const OLD: &str = "0.3.21";

thread_local! {
    /// the last time the updater asked the clock: the fake Supervisor stamps
    /// the backups it makes with it
    static NOW: Cell<i64> = const { Cell::new(0) };
}

/// `2026-12-21T18:04:05.123+00:00` for a time in milliseconds since the epoch.
fn iso(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rest = ms.rem_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}+00:00",
        rest / 3_600_000,
        rest / 60_000 % 60,
        rest / 1000 % 60,
        rest % 1000
    )
}

struct Clk(Cell<i64>);
impl Clock for Clk {
    fn now_ms(&self) -> i64 {
        NOW.with(|n| n.set(self.0.get()));
        self.0.get()
    }
    fn sleep(&self, s: u64) {
        self.0.set(self.0.get() + (s as i64) * 1000);
    }
    fn nonce(&self) -> String {
        "0123456789abcdef0123456789abcdef".into()
    }
}

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

struct Gh {
    on_main: bool,
    attest_ok: bool,
    tamper_tarball: bool,
    tamper_install: bool,
    /// the tag points somewhere else the second time it is looked up
    moves: bool,
    /// GitHub cannot be reached
    down: bool,
    resolved: Cell<u32>,
    /// every commit sha the checks were given
    shas: RefCell<Vec<String>>,
    /// the release has no Mac build
    no_mac: bool,
    /// the Mac build's tarball, or only its installer, is not what was attested
    tamper_mac_tarball: bool,
    tamper_mac_install: bool,
    mac_download_fails: bool,
    attest_mac: bool, // false: only the Mac tarball's attestation is refused
    /// the app version the release's `addons/tentacle/config.yaml` pairs ("": the file is unreadable)
    app_ver: &'static str,
}
impl Gh {
    fn good() -> Gh {
        Gh {
            on_main: true,
            attest_ok: true,
            tamper_tarball: false,
            tamper_install: false,
            moves: false,
            down: false,
            resolved: Cell::new(0),
            shas: RefCell::new(vec![]),
            no_mac: false,
            tamper_mac_tarball: false,
            tamper_mac_install: false,
            attest_mac: true,
            mac_download_fails: false,
            app_ver: "0.1.8",
        }
    }
}
impl Github for Gh {
    fn release_tags(&self) -> Result<Vec<String>, String> {
        if self.down {
            return Err("GitHub does not answer".into());
        }
        Ok(vec![
            "tentacle-v0.3.21".into(),
            "tentacle-v0.3.22".into(),
            "v1".into(),
        ])
    }
    fn resolve_tag(&self, _: &str) -> Result<String, String> {
        let n = self.resolved.get();
        self.resolved.set(n + 1);
        Ok(if self.moves && n > 0 {
            "fedcba9876543210fedcba9876543210fedcba98".into()
        } else {
            SHA.into()
        })
    }
    fn tag_on_main(&self, sha: &str) -> Result<bool, String> {
        self.shas.borrow_mut().push(sha.into());
        Ok(self.on_main)
    }
    fn download(&self, tag: &str, names: &[String], dir: &Path) -> Result<(), String> {
        let mac_only = names.iter().all(|n| n.contains("apple-darwin"));
        if self.mac_download_fails && mac_only {
            return Err("the connection was reset".into());
        }
        if self.no_mac && names.iter().any(|n| n.contains("apple-darwin")) {
            return Err("release asset not found".into());
        }
        let mut sums = String::new();
        // the real SHA256SUMS always has the Mac line too
        if !self.no_mac {
            let mac = format!(
                "tentacle-{}-aarch64-apple-darwin.tar.gz",
                tag.trim_start_matches("tentacle-v")
            );
            sums.push_str(&format!(
                "{}  {mac}\n",
                sha256_hex(format!("tarball {mac}").as_bytes())
            ));
        }
        for n in names.iter().filter(|n| n.ends_with(".tar.gz")) {
            let body = format!("tarball {n}");
            sums.push_str(&format!("{}  {n}\n", sha256_hex(body.as_bytes())));
            let on_disk =
                if self.tamper_tarball || (self.tamper_mac_tarball && n.contains("apple-darwin")) {
                    "evil".to_owned()
                } else {
                    body
                };
            std::fs::write(dir.join(n), on_disk).unwrap();
        }
        std::fs::write(dir.join("SHA256SUMS"), sums).unwrap();
        Ok(())
    }
    fn attest(&self, file: &Path, _: &str, sha: &str) -> Result<(), String> {
        self.shas.borrow_mut().push(sha.into());
        // the Mac tarball alone is downloaded into its own folder again
        let mac = file.parent().is_some_and(|d| d.ends_with("mac"));
        if self.attest_ok && (self.attest_mac || !mac) {
            Ok(())
        } else {
            Err("no valid attestation".into())
        }
    }
    fn file_at_tag(&self, sha: &str, path: &str) -> Result<Vec<u8>, String> {
        self.shas.borrow_mut().push(sha.into());
        if path.ends_with("addons/tentacle/config.yaml") {
            return Ok(if self.app_ver.is_empty() {
                b"name: FlynnOS Tentacle\n".to_vec()
            } else {
                format!(
                    "name: FlynnOS Tentacle\nversion: \"{}\"\nslug: x\n",
                    self.app_ver
                )
                .into_bytes()
            });
        }
        Ok(b"install.sh body".to_vec())
    }
    fn tar_member(&self, _: &Path, member: &str) -> Result<Vec<u8>, String> {
        Ok(
            if self.tamper_install || (self.tamper_mac_install && member.contains("/macos/")) {
                b"other".to_vec()
            } else {
                b"install.sh body".to_vec()
            },
        )
    }
    fn commit_subjects(&self, _: &str, _: &str) -> Result<Vec<String>, String> {
        Ok(vec![
            "fix a (FT-1236) (#837)".into(),
            "fix b (FT-1234, FT-1235)".into(),
        ])
    }
}

#[derive(Clone)]
struct Node {
    id: &'static str,
    name: &'static str,
    kind: &'static str, // linux pikvm nixos ha mac
    arch: &'static str,
    off: bool,
    broken: bool,                          // the new version never becomes healthy
    install_fails: bool,                   // stops before tentacle.prev is refreshed
    rw_fails: bool,                        // a PiKVM that cannot make its root writable
    ro_fails: bool,                        // a PiKVM whose `ro` fails after an install
    log_job_dead: bool, // a Mac whose log job writes nothing with the new version
    log_job_broken: bool, // a Mac whose log job wrote nothing before the update either
    log_job_unasked: Option<&'static str>, // no answer to the check at this version
    fail_after_prev: bool, // stops after tentacle.prev holds the old version
    drop_on_install: bool, // the binary is replaced, then the device goes off
    break_conn: bool,   // the connection breaks, nothing is changed
    rollback_fails: bool,
    no_sudo: bool,          // a Mac whose login needs a password for admin rights
    on_battery: bool,       // a Mac that is not on mains power
    install_exit: i32, // a Mac install that stops with this exit before changing anything (curl's 7 ...)
    switch_then_fail: bool, // the program is replaced, then the installer fails
    dirty: &'static str,
    build_fails: bool,
    build_stderr: &'static str, // what a failing build prints ("": a hash mismatch)
    switch_sleeps: bool,        // the machine goes to sleep during the switch, which lands
    switch_errors: bool,        // the switch fails and makes no generation
    kora_down_on_new: bool,     // Kora cannot be read once the new version is on
    asleep: RefCell<bool>,
    ha_latest: &'static str,
    // HA app fakes
    image_code: &'static str, // what the registry answers for the app image ("": 200)
    backup_fails: bool,       // `ha backups new` fails
    backup_mismatch: bool,    // the backup holds more than the one app
    update_fails: bool,       // `ha addons update` fails and changes nothing
    new_unhealthy: bool,      // the new app version never starts
    restore_fails: bool,      // `ha backups restore` fails
    restore_noop: bool,       // `ha backups restore` says ok and changes nothing
    new_then_fails: bool,     // `ha backups new` makes the backup, then reports a failure
    drop_after_update: bool,  // the connection breaks right after `ha addons update`
    hb_err: bool,             // Kora cannot be read for this device
    hb_wrong_after_restore: bool, // after a restore Kora shows another Tentacle
    hb_mode: &'static str,    // "none_on_new" / "none_on_old": Kora has no heartbeat then
    from_down: bool,          // the old app version is not running
    booting: RefCell<u32>,    // the old version reports `starting` for this many looks
    // the Tentacle version Kora's heartbeat reports for an HA app ("": the app's own version)
    hb_tentacle: &'static str,
    hb_age_s: i64,             // how old the heartbeat is (0: fresh)
    lose_poll: bool,           // the install runs to its end, then its result is lost
    keep_prev: bool,           // the install does not refresh tentacle.prev
    install_busy: bool,        // the install (or switch) is still running after the wait
    cut_list: bool,            // the backup list comes back cut
    switch_lost: Option<bool>, // nixos switch loses the connection; true: a new generation was made
    // state the fake changes
    generation: RefCell<u64>,
    now: RefCell<String>,
    prev: RefCell<String>,
    restored: RefCell<bool>,
}
impl Node {
    fn new(
        id: &'static str,
        name: &'static str,
        kind: &'static str,
        arch: &'static str,
        version: Option<&'static str>,
    ) -> Node {
        Node {
            id,
            name,
            kind,
            arch,
            off: false,
            broken: false,
            install_fails: false,
            rw_fails: false,
            ro_fails: false,
            log_job_dead: false,
            log_job_broken: false,
            log_job_unasked: None,
            fail_after_prev: false,
            drop_on_install: false,
            break_conn: false,
            rollback_fails: false,
            no_sudo: false,
            on_battery: false,
            install_exit: 0,
            switch_then_fail: false,
            prev: RefCell::new(String::new()),
            dirty: "",
            build_fails: false,
            build_stderr: "",
            switch_sleeps: false,
            switch_errors: false,
            kora_down_on_new: false,
            asleep: RefCell::new(false),
            ha_latest: "",
            image_code: "",
            backup_fails: false,
            backup_mismatch: false,
            update_fails: false,
            new_unhealthy: false,
            restore_fails: false,
            restore_noop: false,
            new_then_fails: false,
            drop_after_update: false,
            hb_err: false,
            hb_wrong_after_restore: false,
            hb_mode: "",
            from_down: false,
            booting: RefCell::new(0),
            restored: RefCell::new(false),
            hb_tentacle: "",
            hb_age_s: 0,
            lose_poll: false,
            keep_prev: false,
            install_busy: false,
            cut_list: false,
            switch_lost: None,
            generation: RefCell::new(41),
            now: RefCell::new(version.unwrap_or("").to_owned()),
        }
    }
}

/// A backup the fake Supervisor holds.
#[derive(Clone)]
struct FBackup {
    slug: String,
    name: String,
    typ: &'static str,
    addons: Vec<String>,
    version: String,
    folders: Vec<&'static str>,
    hass: bool,
    /// when the fake Supervisor made it (ms since the epoch)
    created_ms: i64,
}

struct Fx {
    nodes: Vec<Node>,
    log: Vec<(String, String)>,
    tickets: Vec<(String, String)>,
    statuses: Vec<String>,
    comments: Vec<(String, String)>,
    backups: Vec<FBackup>,
    next_backup: u32,
    retired: Vec<(String, String)>,
    /// Cut the run off at a command containing this text (a restarted ARCADE,
    /// a killed process): `(text, after)`. After it, every command fails
    /// until the test sets `dead` back to false.
    cut: Option<(&'static str, bool)>,
    dead: bool,
    /// Planned-work windows as they were said (FT-1435): device id, the kind
    /// of work (or "over"), and how many commands had run by then.
    windows: Vec<(String, String, usize)>,
    file_fails: u32,                // the next ticket filings that fail
    answer: Option<Option<String>>, // None: no question; Some(None): open; Some(Some(a))
    q_ours: bool,
    q_subject: &'static str,
    q_closed: bool,
}
impl Fx {
    fn new(nodes: Vec<Node>) -> Fx {
        Fx {
            nodes,
            log: vec![],
            tickets: vec![],
            file_fails: 0,
            statuses: vec![],
            comments: vec![],
            backups: vec![],
            next_backup: 1,
            retired: vec![],
            cut: None,
            dead: false,
            windows: vec![],
            answer: None,
            q_ours: true,
            q_closed: false,
            q_subject: "HA Tentacle app 0.1.8? [0123456789abcdef0123456789abcdef]",
        }
    }
    fn cmds(&self, name: &str) -> Vec<&str> {
        self.log
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, c)| c.as_str())
            .collect()
    }
    fn touched(&self, name: &str, what: &str) -> bool {
        self.cmds(name).iter().any(|c| c.contains(what))
    }
}

/// What only a Linux rollback says: its refusal of a `tentacle.prev` that is
/// not the version from before the install.
const LINUX_ROLLBACK: &str = "echo 'tentacle.prev is not ";

thread_local! {
    /// Planned work the updater said (FT-1367): device id, kind, minutes.
    static PLANNED: RefCell<Vec<(String, String, u32)>> = const { RefCell::new(Vec::new()) };
}

impl Flynn for Fx {
    fn planned(&mut self, dev: &Dev, what: &str, units: &[&str], minutes: u32) {
        assert_eq!(units, ["tentacle.service"]);
        PLANNED.with(|p| p.borrow_mut().push((dev.id.clone(), what.into(), minutes)));
        self.windows
            .push((dev.id.clone(), what.into(), self.log.len()));
    }
    fn planned_over(&mut self, dev: &Dev, settle_s: u32) {
        assert_eq!(settle_s, flynnos_mcp::fleet::rollout::SETTLE_S);
        self.windows
            .push((dev.id.clone(), "over".into(), self.log.len()));
    }
    fn devices(&mut self) -> Result<Vec<Dev>, String> {
        Ok(self
            .nodes
            .iter()
            .map(|n| Dev {
                id: n.id.into(),
                name: n.name.into(),
            })
            .collect())
    }
    fn run(&mut self, dev: &Dev, cmd: &str, why: &str, l: u32) -> Result<Out, RunErr> {
        if self.dead {
            return Err(RunErr::Other("the run was cut off".into()));
        }
        let hit = self
            .cut
            .is_some_and(|(t, _)| dev.id == "DV-9" && cmd.contains(t));
        if hit && !self.cut.unwrap().1 {
            self.dead = true;
            return Err(RunErr::Other("the run was cut off".into()));
        }
        let mut r = self.run_inner(dev, cmd, why, l);
        if let Ok(o) = &mut r
            && cmd.contains("sha256sum -c --strict")
            && self.nodes.iter().any(|n| n.id == dev.id && n.ro_fails)
        {
            o.stderr.push_str("\nro failed: run ro by hand\n");
        }
        if hit {
            self.dead = true;
            return Err(RunErr::Other("the run was cut off".into()));
        }
        r
    }
    fn heartbeat(&mut self, id: &str) -> Result<Option<Hb>, String> {
        let n = self.nodes.iter().find(|n| n.id == id).unwrap();
        if n.hb_err && id == "DV-9" {
            return Err("Kora does not answer".into());
        }
        let v = n.now.borrow().clone();
        if n.kora_down_on_new && v == "0.3.22" {
            return Err("Kora does not answer".into());
        }
        if n.kind == "ha"
            && ((n.hb_mode == "none_on_new" && v == n.ha_latest)
                || (n.hb_mode == "none_on_old" && v != n.ha_latest))
        {
            return Ok(None);
        }
        // a broken release never sends a heartbeat: Kora still has the old one
        let shown = if n.broken {
            OLD.to_owned()
        } else if n.hb_wrong_after_restore && *n.restored.borrow() {
            "0.3.99".to_owned()
        } else if !n.hb_tentacle.is_empty() {
            n.hb_tentacle.to_owned()
        } else {
            v
        };
        Ok(Some(Hb {
            version: shown,
            age_s: if n.hb_mode == "stale_after_restore" && *n.restored.borrow() {
                1_000
            } else if n.hb_age_s > 0 {
                n.hb_age_s
            } else {
                5
            },
        }))
    }
    fn file_ticket(&mut self, key: &str, subject: &str, body: &str) -> Result<(), String> {
        if self.file_fails > 0 {
            self.file_fails -= 1;
            return Err("the ledger does not answer".into());
        }
        self.tickets
            .push((key.into(), format!("{subject}\n{body}")));
        Ok(())
    }
    fn status_update(&mut self, key: &str, title: &str, _b: &str) -> Result<(), String> {
        self.statuses.push(format!("{key} | {title}"));
        Ok(())
    }
    fn comment(&mut self, _k: &str, t: &str, b: &str) -> Result<(), String> {
        self.comments.push((t.into(), b.into()));
        Ok(())
    }
    fn question(&mut self, id: &str) -> Result<Option<Question>, String> {
        Ok(self.answer.clone().map(|a| Question {
            id: id.into(),
            answer: a,
            ours: self.q_ours,
            subject: self.q_subject.into(),
            closed: self.q_closed,
        }))
    }
    fn retire_question(&mut self, _k: &str, id: &str, reason: &str) -> Result<(), String> {
        if self.q_closed {
            return Err("it is closed already".into());
        }
        self.retired.push((id.into(), reason.into()));
        Ok(())
    }
}

impl Fx {
    fn run_inner(&mut self, dev: &Dev, cmd: &str, _why: &str, _l: u32) -> Result<Out, RunErr> {
        let n = self.nodes.iter().find(|n| n.id == dev.id).unwrap().clone();
        self.log.push((n.name.into(), cmd.into()));
        if n.off || *n.asleep.borrow() {
            return Err(RunErr::Off("does not answer".into()));
        }
        let ok = |s: String| {
            Ok(Out {
                exit: 0,
                stdout: s,
                stderr: String::new(),
                cut: false,
            })
        };
        let fail = |c: i32, e: &str| {
            Ok(Out {
                exit: c,
                stdout: String::new(),
                stderr: e.into(),
                cut: false,
            })
        };
        let now = n.now.borrow().clone();
        if cmd.contains("FLEET_OSLOG") {
            if n.log_job_unasked == Some(now.as_str()) {
                return ok(String::new());
            }
            return ok(if n.log_job_broken || (n.log_job_dead && now == "0.3.22") {
                "FLEET_OSLOG=the log job writes nothing\n".into()
            } else {
                "FLEET_OSLOG=ok\n".into()
            });
        }
        if cmd.contains("FLEET_BUSY") {
            return ok(if n.install_busy {
                "FLEET_BUSY\n".into()
            } else {
                "FLEET_IDLE\n".into()
            });
        }
        if cmd.starts_with("readlink /nix/var/nix/profiles/system") {
            return ok(format!("system-{}-link\n", n.generation.borrow()));
        }
        if cmd.contains("echo sudo=1") {
            // the Mac's own probe
            return ok(format!(
                "os=Darwin\ntentacle={}\nactive=running\nsudo={}\nac={}\n",
                if now.is_empty() {
                    String::new()
                } else {
                    format!("tentacle {now}")
                },
                u8::from(!n.no_sudo),
                u8::from(!n.on_battery)
            ));
        }
        if cmd.contains("echo \"arch=") {
            let mut s = format!("arch={}\n", n.arch);
            match n.kind {
                "mac" => s.push_str("os=Darwin\n"),
                "nixos" => s.push_str("nixos=1\n"),
                "pikvm" => s.push_str("pikvm=1\n"),
                "ha" => s.push_str("ha=1\n"),
                _ => {}
            }
            if n.kind == "mac" {
                // the program is not on the login's PATH: the Linux probe sees nothing
                s.push_str("tentacle=\nactive=\n");
            } else if n.kind != "ha" {
                let active = if n.broken && now == "0.3.22" {
                    "failed"
                } else {
                    "active"
                };
                s.push_str(&format!(
                    "tentacle={}\nactive={active}\n",
                    if now.is_empty() {
                        String::new()
                    } else {
                        format!("tentacle {now}")
                    }
                ));
            }
            return ok(s);
        }
        if cmd.contains("echo \"active=") {
            let active = if n.broken && now == "0.3.22" {
                "failed"
            } else {
                "active"
            };
            return ok(format!("active={active}\nversion={now}\n"));
        }
        if cmd.contains("sha256sum -c --strict") || cmd.contains("shasum -a 256 -c --strict") {
            if n.on_battery && n.kind == "mac" {
                return fail(66, "on battery: not updating a Mac that may sleep half way");
            }
            if n.no_sudo && n.kind == "mac" {
                return fail(
                    65,
                    "the updater login has no admin right without a password here",
                );
            }
            if n.install_exit != 0 {
                return fail(n.install_exit, "curl: (7) Failed to connect");
            }
            let node = self.nodes.iter_mut().find(|x| x.id == dev.id).unwrap();
            if n.break_conn {
                return Err(RunErr::Other("the connection broke".into()));
            }
            if n.rw_fails {
                return fail(
                    78,
                    "rw failed (mount: /: must be superuser): the root was not made writable, nothing was changed",
                );
            }
            if n.install_fails {
                return fail(1, "curl: could not fetch");
            }
            if !n.keep_prev {
                *node.prev.borrow_mut() = now.clone();
            }
            let saved = "FLEET_PREV_SAVED\n".to_owned();
            if n.fail_after_prev {
                return Ok(Out {
                    exit: 1,
                    stdout: saved,
                    stderr: "install.sh: boom".into(),
                    cut: false,
                });
            }
            *node.now.borrow_mut() = "0.3.22".into();
            if n.switch_then_fail {
                return Ok(Out {
                    exit: 1,
                    stdout: saved,
                    stderr: "install.sh: could not load the job".into(),
                    cut: false,
                });
            }
            if n.lose_poll {
                return Err(RunErr::Other("the connection broke".into()));
            }
            if n.drop_on_install {
                node.off = true;
                return Err(RunErr::Off("the device went off".into()));
            }
            return ok(saved);
        }
        // a rollback: the Linux one by its guard, the Mac one by launchd. The
        // guard is what is matched, so a rollback without it is not one.
        if cmd.contains(LINUX_ROLLBACK) || cmd.contains("kickstart -k") {
            let node = self.nodes.iter().find(|x| x.id == dev.id).unwrap();
            let want = cmd
                .split("= 'tentacle ")
                .nth(1)
                .and_then(|r| r.split('\'').next())
                .unwrap_or("");
            if n.rollback_fails && cmd.contains("kickstart -k") {
                return fail(1, "launchctl: could not restart the job");
            }
            if *node.prev.borrow() != want {
                return fail(
                    if n.kind == "mac" { 71 } else { 6 },
                    "tentacle.prev is not the running version before the install",
                );
            }
            node.now.replace(want.into());
            return ok(String::new());
        }
        if cmd.contains("journalctl") {
            return ok("tentacle: failed to start\n".into());
        }
        if cmd.contains("status --porcelain") {
            return ok(n.dirty.to_owned());
        }
        if cmd.contains("nixos-rebuild build") {
            return if n.build_fails {
                fail(
                    1,
                    if n.build_stderr.is_empty() {
                        "hash mismatch in fixed-output derivation"
                    } else {
                        n.build_stderr
                    },
                )
            } else {
                ok(String::new())
            };
        }
        if cmd.contains("nixos-rebuild switch --flake") {
            let node = self.nodes.iter().find(|x| x.id == dev.id).unwrap();
            if n.switch_errors {
                return fail(1, "error: the configuration could not be activated");
            }
            if n.switch_lost != Some(false) {
                node.now.replace("0.3.22".into());
                *node.generation.borrow_mut() += 1;
            }
            if n.switch_sleeps {
                node.now.replace("0.3.22".into());
                node.asleep.replace(true);
                return Err(RunErr::Off("went to sleep".into()));
            }
            if n.switch_lost.is_some() {
                return Err(RunErr::Other("the connection broke".into()));
            }
            return ok(String::new());
        }
        if cmd.contains("--switch-generation") {
            if n.rollback_fails {
                return fail(1, "nixos-rebuild: could not switch");
            }
            let node = self.nodes.iter().find(|x| x.id == dev.id).unwrap();
            node.now.replace(OLD.into());
            let to = cmd
                .split("--switch-generation ")
                .nth(1)
                .and_then(|r| r.split(' ').next())
                .and_then(|r| r.parse().ok())
                .expect("a generation number");
            node.generation.replace(to);
            return ok(String::new());
        }
        if cmd.contains("/options") {
            return ok(String::new());
        }
        if cmd.contains("ha store reload") {
            return ok(r#"{"result":"ok","data":{"addons":[{"slug":"core_ssh"},{"slug":"a1b2c3d4_flynnos_tentacle"}]}}"#.into());
        }
        if cmd.contains("ghcr.io/") {
            let c = if n.image_code.is_empty() {
                "200"
            } else {
                n.image_code
            };
            return ok(format!("FLYNNOS_IMAGE {c}\n"));
        }
        if cmd.contains("ha addons info") {
            let cur = if now.is_empty() {
                "0.1.7".to_owned()
            } else {
                now
            };
            let upd = cur != n.ha_latest;
            let booting = {
                // the counter lives on the real node, not on the copy `n`
                let real = self.nodes.iter().find(|x| x.id == dev.id).unwrap();
                let mut b = real.booting.borrow_mut();
                let on = *b > 0 && cur != n.ha_latest;
                if on {
                    *b -= 1;
                }
                on
            };
            let state = if booting {
                "starting"
            } else if (n.new_unhealthy && cur == n.ha_latest) || (n.from_down && cur != n.ha_latest)
            {
                "stopped"
            } else {
                "started"
            };
            return ok(format!(
                r#"{{"result":"ok","data":{{"version":"{cur}","version_latest":"{}","update_available":{upd},"state":"{state}"}}}}"#,
                n.ha_latest
            ));
        }
        if cmd.starts_with("ha addons update") {
            if n.update_fails {
                return fail(1, "could not pull the image");
            }
            self.nodes
                .iter()
                .find(|x| x.id == dev.id)
                .unwrap()
                .now
                .replace(n.ha_latest.into());
            if n.drop_after_update {
                self.nodes.iter_mut().find(|x| x.id == dev.id).unwrap().off = true;
                return Err(RunErr::Other("the connection broke".into()));
            }
            return ok(String::new());
        }
        let word_after = |flag: &str| -> String {
            cmd.split(flag)
                .nth(1)
                .and_then(|r| r.trim_start().strip_prefix('\''))
                .and_then(|r| r.split('\'').next())
                .unwrap_or("")
                .to_owned()
        };
        if cmd.starts_with("ha backups new") {
            if n.backup_fails {
                return fail(1, "no space left");
            }
            let (app, name) = (word_after("--app"), word_after("--name"));
            let slug = format!("b{:07x}", self.next_backup);
            self.next_backup += 1;
            let mut addons = vec![app];
            if n.backup_mismatch {
                addons.push("core_ssh".into());
            }
            self.backups.push(FBackup {
                slug: slug.clone(),
                name,
                typ: "partial",
                addons,
                version: now,
                folders: vec![],
                hass: false,
                created_ms: NOW.with(Cell::get),
            });
            if n.new_then_fails {
                return fail(1, "timed out waiting for the Supervisor");
            }
            return ok(format!(r#"{{"result":"ok","data":{{"slug":"{slug}"}}}}"#));
        }
        if cmd.starts_with("ha backups info") {
            let slug = word_after("info");
            let Some(b) = self.backups.iter().find(|b| b.slug == slug) else {
                return fail(1, "backup not found");
            };
            let apps: Vec<String> = b
                .addons
                .iter()
                .map(|a| format!(r#"{{"slug":"{a}","version":"{}"}}"#, b.version))
                .collect();
            return ok(format!(
                r#"{{"result":"ok","data":{{"slug":"{}","name":"{}","type":"{}","date":"{}","size":12.5,"size_bytes":13107200,"compressed":true,"protected":false,"supervisor_version":"2026.12.4","homeassistant":null,"location":null,"locations":[null],"folders":[],"homeassistant_exclude_database":false,"extra":{{}},"addons":[{}]}}}}"#,
                b.slug,
                b.name,
                b.typ,
                iso(b.created_ms),
                apps.join(",")
            ));
        }
        if cmd.starts_with("ha backups restore") {
            if n.restore_fails {
                return fail(1, "restore failed");
            }
            let slug = word_after("restore");
            let Some(b) = self.backups.iter().find(|b| b.slug == slug) else {
                return fail(1, "backup not found");
            };
            if !n.restore_noop {
                *self
                    .nodes
                    .iter()
                    .find(|x| x.id == dev.id)
                    .unwrap()
                    .restored
                    .borrow_mut() = true;
                let v = b.version.clone();
                self.nodes
                    .iter()
                    .find(|x| x.id == dev.id)
                    .unwrap()
                    .now
                    .replace(v);
            }
            return ok(String::new());
        }
        if cmd.starts_with("ha backups remove") {
            let slug = word_after("remove");
            self.backups.retain(|b| b.slug != slug);
            return ok(String::new());
        }
        if cmd.contains("ha backups --raw-json") {
            let rows: Vec<String> = self
                .backups
                .iter()
                .map(|b| {
                    let apps: Vec<String> = b.addons.iter().map(|a| format!("\"{a}\"")).collect();
                    let fs: Vec<String> = b.folders.iter().map(|f| format!("\"{f}\"")).collect();
                    format!(
                        r#"{{"slug":"{}","name":"{}","type":"{}","content":{{"homeassistant":{},"folders":[{}],"addons":[{}]}}}}"#,
                        b.slug,
                        b.name,
                        b.typ,
                        b.hass,
                        fs.join(","),
                        apps.join(",")
                    )
                })
                .collect();
            let mut o = ok(format!(
                r#"{{"result":"ok","data":{{"backups":[{}]}}}}"#,
                rows.join(",")
            ));
            if n.cut_list {
                // only the end of the answer, as the `device` tool gives it
                if let Ok(o) = &mut o {
                    o.stdout = o.stdout.split_off(o.stdout.len() / 2);
                    o.cut = true;
                }
            }
            return o;
        }
        ok(String::new())
    }
}

fn setup(tag: &str) -> (Config, State, Clk) {
    let d = std::env::temp_dir().join(format!("fleet-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let cfg = Config {
        work_dir: d.join("work"),
        health_wait_s: 60,
        health_poll_s: 10,
        ..Config::default()
    };
    (
        cfg,
        State::open(&d.join("state")).unwrap(),
        Clk(Cell::new(1_000_000)),
    )
}

fn out(r: &Report, name: &str) -> Outcome {
    r.rows
        .iter()
        .find(|x| x.name == name)
        .unwrap()
        .outcome
        .clone()
}

fn fleet() -> Vec<Node> {
    vec![
        Node::new("DV-5", "NUC", "linux", "x86_64", Some(OLD)),
        Node::new("DV-1", "ARCADE", "linux", "aarch64", Some(OLD)),
        Node::new("DV-8", "KVM", "pikvm", "aarch64", Some(OLD)),
        Node::new("DV-15", "SAW", "linux", "aarch64", Some(OLD)),
    ]
}

#[test]
fn canary_first_off_device_waits_then_catches_up() {
    let mut nodes = fleet();
    nodes[3].off = true;
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("happy");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.refused, None, "{}", r.line());
    assert_eq!(r.rows[0].name, "ARCADE", "the canary is first");
    assert!(matches!(out(&r, "ARCADE"), Outcome::Updated(_)));
    assert!(matches!(out(&r, "NUC"), Outcome::Updated(_)));
    assert!(matches!(out(&r, "KVM"), Outcome::Updated(_)));
    assert!(matches!(out(&r, "SAW"), Outcome::Waiting(_)));
    // the canary was installed and checked before the next device saw an install
    let first_other_install = fx
        .log
        .iter()
        .position(|(n, c)| n != "ARCADE" && c.contains("sha256sum -c --strict"))
        .unwrap();
    let canary_health = fx
        .log
        .iter()
        .rposition(|(n, c)| n == "ARCADE" && c.contains("echo \"active="))
        .unwrap();
    assert!(canary_health < first_other_install);
    // the PiKVM went through rw ... ro
    assert!(fx.touched("KVM", "--pikvm"));
    // the record: one status line, comments on the three tickets, once
    assert_eq!(fx.statuses.len(), 1);
    assert!(
        fx.statuses[0].contains("3 done, 1 waiting, 0 rolled back"),
        "{}",
        fx.statuses[0]
    );
    let ids: Vec<&str> = fx.comments.iter().map(|c| c.0.as_str()).collect();
    assert_eq!(ids, ["FT-1236", "FT-1234", "FT-1235"]);

    // SAW comes back: the next run updates only it, and writes a new line
    fx.nodes[3].off = false;
    fx.log.clear();
    fx.comments.clear();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "SAW"), Outcome::Updated(_)),
        "{}",
        r.line()
    );
    for n in ["ARCADE", "NUC", "KVM"] {
        assert_eq!(out(&r, n), Outcome::Current);
        assert!(
            !fx.touched(n, "sha256sum -c --strict"),
            "{n} was installed again"
        );
    }
    assert_eq!(fx.statuses.len(), 2);
    assert!(fx.statuses[1].contains("4 done, 0 waiting"));
    assert!(
        fx.comments.is_empty(),
        "the PR tickets are told once per version"
    );

    // and a third run changes and writes nothing
    fx.log.clear();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.updated(), 0);
    assert_eq!(fx.statuses.len(), 2);
    assert!(
        fx.log
            .iter()
            .all(|(_, c)| !c.contains("sha256sum -c --strict"))
    );
}

#[test]
fn a_broken_canary_is_rolled_back_ticketed_and_stops_the_rollout() {
    let mut nodes = fleet();
    nodes[1].broken = true; // ARCADE
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("broken");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "ARCADE"), Outcome::Failed(_)),
        "{}",
        r.line()
    );
    assert!(r.halted);
    assert!(
        fx.touched("ARCADE", LINUX_ROLLBACK),
        "restored tentacle.prev"
    );
    assert_eq!(*fx.nodes[1].now.borrow(), OLD);
    assert_eq!(fx.tickets.len(), 1);
    assert!(fx.tickets[0].1.contains("tentacle: failed to start"));
    for n in ["NUC", "KVM", "SAW"] {
        assert!(matches!(out(&r, n), Outcome::NotTried(_)));
        assert!(fx.cmds(n).is_empty(), "{n} was touched");
    }
    assert!(
        fx.comments.is_empty(),
        "no PR ticket is told about a failed rollout"
    );
    // the next timer run does not try the halted version again
    fx.log.clear();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(r.refused.unwrap().contains("halted"));
    assert!(fx.log.is_empty());
}

/// FT-1860: one PiKVM that cannot switch its root does not block the rest,
/// except as the canary.
#[test]
fn a_pikvm_that_cannot_go_rw_fails_alone() {
    let mut nodes = fleet();
    nodes[0].kind = "pikvm"; // NUC: not the canary, and others come after it
    nodes[0].rw_fails = true;
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("rw-fails");
    for run in 0..2 {
        fx.log.clear();
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        let Outcome::Failed(why) = out(&r, "NUC") else {
            panic!("{run}: {}", r.line())
        };
        assert!(why.contains("nothing was changed"), "{why}");
        assert!(
            matches!(out(&r, "KVM"), Outcome::Updated(_) | Outcome::Current),
            "{run}: {}",
            r.line()
        );
        assert!(!r.halted && r.failed() == 1 && r.exit_code() == 1);
        assert!(st.halted(v(22)).is_none());
        assert!(!rolled_back(&fx, "NUC"), "a rollback was sent");
        let id = fx.nodes.iter().find(|n| n.name == "NUC").unwrap().id;
        assert!(st.pending(id).is_none());
    }
    assert_eq!(fx.tickets.len(), 1, "one ticket for both runs");
    assert!(fx.tickets[0].1.contains("goes on to the other devices"));
    // nothing was changed, so nothing is counted as rolled back (FT-1863)
    assert!(
        fx.statuses[0].contains("0 rolled back, 1 failed without a rollback"),
        "{}",
        fx.statuses[0]
    );
}

/// FT-1863: `ro` failing after an install is said; the install counts.
#[test]
fn a_pikvm_left_writable_is_reported() {
    for fails_too in [false, true] {
        let mut nodes = fleet();
        nodes[0].kind = "pikvm";
        nodes[0].ro_fails = true;
        nodes[0].fail_after_prev = fails_too;
        let mut fx = Fx::new(nodes);
        let (cfg, st, clk) = setup(if fails_too { "ro-both" } else { "ro-only" });
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        match out(&r, "NUC") {
            Outcome::Updated(_) => assert!(!fails_too, "{}", r.line()),
            Outcome::Failed(why) => {
                assert!(fails_too, "{why}");
                assert!(why.contains("install.sh: boom"), "{why}");
                assert!(why.contains("the disk stayed writable"), "{why}");
            }
            o => panic!("{o:?}"),
        }
        let said = fx
            .tickets
            .iter()
            .filter(|t| t.1.starts_with("NUC: the disk stayed writable\n"))
            .count();
        assert_eq!(said, 1, "{:?}", fx.tickets);
    }
}

#[test]
fn a_canary_that_cannot_go_rw_still_halts() {
    let mut nodes = fleet();
    nodes[1].kind = "pikvm"; // ARCADE, the canary
    nodes[1].rw_fails = true;
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("rw-canary");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "ARCADE"), Outcome::Failed(_)),
        "{}",
        r.line()
    );
    assert!(r.halted);
    for n in ["NUC", "KVM"] {
        assert!(matches!(out(&r, n), Outcome::NotTried(_)), "{}", r.line());
    }
}

#[test]
fn a_failed_install_on_a_later_device_halts_the_rest() {
    let mut nodes = fleet();
    nodes[0].install_fails = true; // NUC sorts after ARCADE (DV-1) and before KVM? ids: DV-1, DV-15, DV-5, DV-8
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("later");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "ARCADE"), Outcome::Updated(_)));
    assert!(matches!(out(&r, "NUC"), Outcome::Failed(_)));
    assert!(matches!(out(&r, "KVM"), Outcome::NotTried(_)));
    assert_eq!(fx.tickets.len(), 1);
}

#[test]
fn nothing_untrusted_reaches_a_device() {
    for (label, gh) in [
        (
            "not on main",
            Gh {
                on_main: false,
                ..Gh::good()
            },
        ),
        (
            "no attestation",
            Gh {
                attest_ok: false,
                ..Gh::good()
            },
        ),
        (
            "checksum",
            Gh {
                tamper_tarball: true,
                ..Gh::good()
            },
        ),
        (
            "install.sh",
            Gh {
                tamper_install: true,
                ..Gh::good()
            },
        ),
    ] {
        let mut fx = Fx::new(fleet());
        let (cfg, st, clk) = setup(&format!("trust-{}", label.replace(' ', "")));
        let r = run_once(&cfg, &mut fx, &gh, &clk, &st);
        assert!(r.refused.is_some(), "{label}");
        assert!(fx.log.is_empty(), "{label}: a device was touched");
        assert!(fx.statuses.is_empty() && fx.tickets.is_empty());
    }
}

#[test]
fn the_canary_must_be_on_the_list() {
    let mut fx = Fx::new(vec![Node::new("DV-5", "NUC", "linux", "x86_64", Some(OLD))]);
    let (cfg, st, clk) = setup("nocanary");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(r.refused.unwrap().contains("canary"));
    assert!(fx.log.is_empty());
}

#[test]
fn newer_missing_and_unknown_are_left_alone() {
    let nodes = vec![
        Node::new("DV-1", "ARCADE", "linux", "aarch64", Some("0.3.22")),
        Node::new("DV-2", "AHEAD", "linux", "aarch64", Some("0.4.0")),
        Node::new("DV-3", "BARE", "linux", "aarch64", None),
        Node::new("DV-4", "ODD", "linux", "riscv64", Some(OLD)),
    ];
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("skips");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(out(&r, "ARCADE"), Outcome::Current);
    for n in ["AHEAD", "BARE", "ODD"] {
        assert!(matches!(out(&r, n), Outcome::Skipped(_)), "{n}");
    }
    assert!(
        fx.log
            .iter()
            .all(|(_, c)| !c.contains("sha256sum -c --strict"))
    );
}

fn with_ha() -> Fx {
    let mut ha = Node::new("DV-9", "HA", "ha", "aarch64", None);
    ha.ha_latest = "0.1.8";
    *ha.now.borrow_mut() = "0.1.7".into();
    Fx::new(vec![
        Node::new("DV-1", "ARCADE", "linux", "aarch64", Some(OLD)),
        ha,
    ])
}

// ---- FT-1317: the HA app updates by itself, after a backup, no question ----

const APP: &str = "a1b2c3d4_flynnos_tentacle";
const NONCE: &str = "0123456789abcdef0123456789abcdef";

/// Every `ha` line the updater sent to the HA device stays inside the one app
/// and its backups: never core, the host, the OS or the Supervisor, and a
/// restore always says it is partial for the one app and not Home Assistant.
fn assert_core_untouched(fx: &Fx) {
    for cmd in fx.cmds("HA") {
        for bad in ["ha core", "ha host", "ha os", "ha supervisor", "reboot"] {
            assert!(!cmd.contains(bad), "{bad} in {cmd}");
        }
        for line in cmd.lines().filter(|l| l.starts_with("ha ")) {
            assert!(
                line.starts_with("ha addons")
                    || line.starts_with("ha store reload")
                    || line.starts_with("ha backups"),
                "{line}"
            );
            if line.starts_with("ha backups restore") {
                assert!(line.contains(&format!("--app '{APP}'")), "{line}");
                assert!(line.contains("--homeassistant=false"), "{line}");
            }
            if line.starts_with("ha backups new") {
                assert!(line.contains(&format!("--app '{APP}'")), "{line}");
                assert!(!line.contains("--folders"), "{line}");
            }
        }
    }
}

fn ha_pos(fx: &Fx, starts: &str) -> usize {
    fx.cmds("HA")
        .iter()
        .position(|c| c.contains(starts))
        .unwrap_or_else(|| panic!("no command with {starts}: {:?}", fx.cmds("HA")))
}

fn ha_count(fx: &Fx, what: &str) -> usize {
    fx.cmds("HA").iter().filter(|c| c.contains(what)).count()
}

fn ha_node(fx: &Fx) -> &Node {
    fx.nodes.iter().find(|n| n.id == "DV-9").unwrap()
}

fn old_fleet_backup(slug: &str, at: &str) -> FBackup {
    FBackup {
        slug: slug.into(),
        name: format!("tentacle-fleet app update 0.1.{at} to 0.1.{at} {NONCE}"),
        typ: "partial",
        addons: vec![APP.into()],
        version: "0.1.5".into(),
        folders: vec![],
        hass: false,
        created_ms: 0,
    }
}

#[test]
fn the_ha_app_updates_by_itself_after_a_confirmed_backup() {
    let mut fx = with_ha();
    let (cfg, st, clk) = setup("ha-normal");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(
        out(&r, "HA"),
        Outcome::Updated("0.1.7".into()),
        "{}",
        r.line()
    );
    assert_eq!(r.rows[0].name, "ARCADE", "the canary goes first");
    assert!(matches!(r.rows[0].outcome, Outcome::Updated(_)));
    // order: backup, check it, update, options, restart, health
    let new = ha_pos(&fx, "ha backups new");
    let info = ha_pos(&fx, "ha backups info");
    let upd = ha_pos(&fx, "ha addons update");
    let opt = ha_pos(&fx, "/options");
    let rst = ha_pos(&fx, "ha addons restart");
    assert!(new < info && info < upd && upd < opt && opt < rst);
    // the backup is of this one app, named by the pattern, and recorded
    let c = fx.cmds("HA");
    assert!(c[new].contains(&format!("--app '{APP}'")));
    assert!(c[new].contains(&format!(
        "--name 'tentacle-fleet app update 0.1.7 to 0.1.8 {NONCE}'"
    )));
    assert_eq!(fx.backups.len(), 1);
    let rec = st.ha_backups("DV-9");
    assert_eq!(rec.len(), 1);
    assert_eq!(rec[0].slug, fx.backups[0].slug);
    // no question was asked or answered, and nothing failed
    assert!(fx.tickets.is_empty() && fx.retired.is_empty());
    assert_eq!(ha_node(&fx).now.borrow().as_str(), "0.1.8");
    assert_eq!(
        ha_count(&fx, "ha addons restart"),
        1,
        "the app is restarted once"
    );
    assert_core_untouched(&fx);
}

#[test]
fn no_backup_means_no_update_and_a_ticket() {
    for case in ["fails", "holds more than the app"] {
        let mut fx = with_ha();
        match case {
            "fails" => fx.nodes[1].backup_fails = true,
            _ => fx.nodes[1].backup_mismatch = true,
        }
        let (cfg, st, clk) = setup(&format!("ha-nobackup-{}", case.len()));
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        let Outcome::Unreachable(w) = out(&r, "HA") else {
            panic!("{case}: {}", r.line())
        };
        assert!(w.contains("no confirmed backup"), "{case}: {w}");
        for what in ["ha addons update", "ha addons restart", "/options"] {
            assert!(!fx.touched("HA", what), "{case}: {what}");
        }
        assert_eq!(ha_node(&fx).now.borrow().as_str(), "0.1.7");
        assert_eq!(fx.tickets.len(), 1, "{case}");
        assert!(fx.tickets[0].1.contains("no backup"), "{case}");
        assert!(!r.halted, "a missing backup is not a bad release");
        assert!(
            st.ha_bad("DV-9", "0.1.8").is_none(),
            "{case}: not the version's fault"
        );
        assert_core_untouched(&fx);
    }
}

#[test]
fn a_failed_update_that_changed_nothing_is_ticketed_and_not_tried_again() {
    let mut fx = with_ha();
    fx.nodes[1].update_fails = true;
    let (cfg, st, clk) = setup("ha-update-fails");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Failed(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("ha addons update failed"), "{w}");
    // the app never changed, so there is nothing to restore
    assert!(!fx.touched("HA", "ha backups restore"));
    assert!(!fx.touched("HA", "ha addons restart"));
    assert_eq!(ha_node(&fx).now.borrow().as_str(), "0.1.7");
    assert_eq!(fx.tickets.len(), 1);
    assert!(st.ha_bad("DV-9", "0.1.8").is_some());
    assert_core_untouched(&fx);
}

/// The command that accepts a restored app's new key (FT-1401).
const NEW_KEY: &str = "`sudo flynnosd owner kora accept DV-9 <fingerprint>`";
/// Said when a restore was begun and may not have run.
const IF_WAITING: &str = "Accept a new key only if one is waiting";
/// And the one for the watcher grant that the new key ends.
const GRANT_AGAIN: &str = "`sudo flynnosd owner kora grant accept DV-9 <fingerprint>`";

#[test]
fn when_health_fails_this_app_is_restored_from_its_backup() {
    let mut fx = with_ha();
    fx.nodes[1].new_unhealthy = true;
    let (cfg, st, clk) = setup("ha-restore-ok");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Failed(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("restored from backup"), "{w}");
    assert!(w.contains("not healthy"), "{w}");
    // the restore names the backup made for this update, this one app, and not Home Assistant
    let slug = fx.backups[0].slug.clone();
    let c = fx.cmds("HA");
    let rs = c
        .iter()
        .find(|c| c.starts_with("ha backups restore"))
        .expect("restored");
    assert!(rs.contains(&format!("'{slug}'")), "{rs}");
    assert!(ha_pos(&fx, "ha addons restart") < ha_pos(&fx, "ha backups restore"));
    assert_eq!(ha_count(&fx, "ha backups restore"), 1);
    // FT-1401: the restored app has a new key, and every text says so
    assert!(w.contains(NEW_KEY), "{w}");
    assert!(fx.tickets[0].1.contains(NEW_KEY), "{}", fx.tickets[0].1);
    assert!(w.contains(GRANT_AGAIN), "{w}");
    assert!(fx.tickets[0].1.contains(GRANT_AGAIN), "{}", fx.tickets[0].1);
    // it is healthy on the old version again, ticketed, and that version is bad
    assert_eq!(ha_node(&fx).now.borrow().as_str(), "0.1.7");
    assert_eq!(fx.tickets.len(), 1);
    assert!(fx.tickets[0].1.contains("restored"), "{}", fx.tickets[0].1);
    assert!(!fx.tickets[0].1.contains("RESTORE ALSO FAILED"));
    // the ticket says the rollout stays halted even though the restore worked, and how to resume
    assert!(
        fx.tickets[0]
            .1
            .contains("stays halted even if the restore worked")
    );
    assert!(fx.tickets[0].1.contains("halted-0.3.22"));
    assert!(st.ha_bad("DV-9", "0.1.8").is_some());
    assert!(st.ha_pending("DV-9").is_none(), "settled: no marker left");
    assert!(r.halted);
    assert_core_untouched(&fx);
}

#[test]
fn when_the_restore_fails_too_the_ticket_says_so_and_nothing_more_is_tried() {
    for noop in [false, true] {
        let mut fx = with_ha();
        fx.nodes[1].new_unhealthy = true;
        if noop {
            // the Supervisor says ok but the app stays on the new version
            fx.nodes[1].restore_noop = true;
        } else {
            fx.nodes[1].restore_fails = true;
        }
        let (cfg, st, clk) = setup(&format!("ha-restore-fails-{noop}"));
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        let Outcome::Failed(w) = out(&r, "HA") else {
            panic!("{}", r.line())
        };
        assert!(w.contains("RESTORE ALSO FAILED"), "{noop}: {w}");
        assert!(w.contains(NEW_KEY), "{noop}: {w}");
        assert!(w.contains(IF_WAITING), "{noop}: {w}");
        assert_eq!(fx.tickets.len(), 1);
        assert!(fx.tickets[0].1.contains("RESTORE ALSO FAILED"), "{noop}");
        assert!(
            fx.tickets[0].1.contains(&fx.backups[0].slug),
            "{noop}: names the backup"
        );
        // one restore, no second try, no extra restart
        assert_eq!(ha_count(&fx, "ha backups restore"), 1, "{noop}");
        assert_eq!(ha_count(&fx, "ha addons restart"), 1, "{noop}");
        assert!(st.ha_bad("DV-9", "0.1.8").is_some());
        assert_core_untouched(&fx);
    }
}

#[test]
fn a_version_marked_bad_is_not_tried_again_but_a_newer_one_is() {
    let mut fx = with_ha();
    let (cfg, st, clk) = setup("ha-bad");
    st.set_ha_bad("DV-9", "0.1.8", "health failed").unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Waiting(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("not tried again"), "{w}");
    assert!(!fx.touched("HA", "ha backups") && !fx.touched("HA", "ha addons update"));
    // the store moves on to 0.1.9: that one is tried (backup first)
    fx.nodes[1].ha_latest = "0.1.9";
    let mut gh = Gh::good();
    gh.app_ver = "0.1.9";
    let r = run_once(&cfg, &mut fx, &gh, &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    assert!(ha_pos(&fx, "ha backups new") < ha_pos(&fx, "ha addons update"));
    // another device's version marker does not count
    let mut fx = with_ha();
    let (cfg, st2, clk) = setup("ha-bad-other");
    st2.set_ha_bad("DV-1", "0.1.8", "x").unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st2);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
}

// ---- FT-1317 review: no pile of backups, cut-off runs resume, unknown is not failed ----

fn state_dir(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir()
        .join(format!("fleet-test-{tag}-{}", std::process::id()))
        .join("state")
}

fn later(clk: &Clk, hours: i64) {
    clk.0.set(clk.0.get() + hours * 60 * 60 * 1000);
}

fn distinct_ticket_keys(fx: &Fx) -> usize {
    let mut k: Vec<&str> = fx.tickets.iter().map(|(k, _)| k.as_str()).collect();
    k.sort();
    k.dedup();
    k.len()
}

#[test]
fn a_backup_that_can_never_be_confirmed_is_made_once_then_given_up_on() {
    let mut fx = with_ha();
    fx.nodes[1].backup_mismatch = true; // `info` never matches
    let (cfg, st, clk) = setup("ha-pile");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "HA"), Outcome::Unreachable(_)),
        "{}",
        r.line()
    );
    // straight away again: it waits, and makes nothing
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Waiting(_)), "{}", r.line());
    for _ in 0..2 {
        later(&clk, 3);
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(
            matches!(out(&r, "HA"), Outcome::Unreachable(_)),
            "{}",
            r.line()
        );
    }
    later(&clk, 3);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Unreachable(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("gave up"), "{w}");
    for _ in 0..3 {
        later(&clk, 3);
        run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    }
    // bounded by the tries: a backup that is more than a few hours old by its
    // own date is not reused, so the third try made a second one, and then it
    // gave up; never an update
    assert_eq!(fx.backups.len(), 2, "backups piled up");
    assert_eq!(ha_count(&fx, "ha backups new"), 2);
    assert!(!fx.touched("HA", "ha addons update"));
    assert_eq!(
        distinct_ticket_keys(&fx),
        2,
        "one ticket, and one when it gave up"
    );
    assert_core_untouched(&fx);
}

#[test]
fn a_backup_that_was_made_but_reported_as_failed_is_found_by_its_name() {
    let mut fx = with_ha();
    fx.nodes[1].new_then_fails = true; // made, then the call times out
    let (cfg, st, clk) = setup("ha-new-timeout");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    assert_eq!(fx.backups.len(), 1, "a second backup was made");
    assert_eq!(ha_count(&fx, "ha backups new"), 1);
    assert!(fx.tickets.is_empty());
}

fn plant_old(fx: &mut Fx, st: &State, n: usize) {
    for i in 0..n {
        let slug = format!("b0000a{:02}", i + 1);
        let b = old_fleet_backup(&slug, &format!("{}", i + 1));
        st.add_ha_backup(
            "DV-9",
            flynnos_mcp::fleet::state::HaBackup {
                slug: b.slug.clone(),
                at_ms: 100 * (i as i64 + 1),
                name: b.name.clone(),
            },
        )
        .unwrap();
        fx.backups.push(b);
    }
}

#[test]
fn old_backups_are_cleaned_up_on_the_failure_paths_too() {
    // a failed update that is restored
    let mut fx = with_ha();
    fx.nodes[1].new_unhealthy = true;
    let (cfg, st, clk) = setup("ha-clean-fail");
    plant_old(&mut fx, &st, 4);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Failed(_)), "{}", r.line());
    assert_eq!(
        fx.backups.len(),
        3,
        "{:?}",
        fx.backups.iter().map(|b| &b.slug).collect::<Vec<_>>()
    );
    // no confirmed backup
    let mut fx = with_ha();
    fx.nodes[1].backup_mismatch = true;
    let (cfg, st, clk) = setup("ha-clean-nobackup");
    plant_old(&mut fx, &st, 4);
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(
        fx.backups.len(),
        3,
        "the unconfirmed one and two older ones"
    );
    assert!(st.ha_backups("DV-9").len() <= 3);
}

#[test]
fn a_run_cut_off_at_any_step_is_settled_by_the_next_run() {
    let steps: [(&'static str, bool); 8] = [
        ("ha backups new", true),
        ("ha backups info", false),
        ("ha addons update", false),
        ("ha addons update", true),
        ("/options", true),
        ("ha addons restart", false),
        ("ha addons restart", true),
        ("ha addons info", true),
    ];
    for (i, (what, after)) in steps.into_iter().enumerate() {
        let mut fx = with_ha();
        fx.cut = Some((what, after));
        let (cfg, st, clk) = setup(&format!("ha-cut-{i}"));
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        let o = out(&r, "HA");
        assert!(
            matches!(o, Outcome::Unreachable(_) | Outcome::Waiting(_)),
            "{what} {after}: {o:?}"
        );
        assert!(fx.dead, "{what} {after}: the cut did not happen");
        // the process is back
        fx.dead = false;
        fx.cut = None;
        later(&clk, 3);
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(
            matches!(out(&r, "HA"), Outcome::Updated(_)),
            "{what} {after}: {}",
            r.line()
        );
        assert_eq!(
            ha_node(&fx).now.borrow().as_str(),
            "0.1.8",
            "{what} {after}"
        );
        assert_eq!(fx.backups.len(), 1, "{what} {after}: a second backup");
        assert!(
            st.ha_pending("DV-9").is_none(),
            "{what} {after}: marker left"
        );
        assert!(!fx.touched("HA", "ha backups restore"), "{what} {after}");
        assert_core_untouched(&fx);
    }
}

#[test]
fn a_run_cut_off_while_restoring_is_finished_by_the_next_run() {
    for (i, after) in [false, true].into_iter().enumerate() {
        let mut fx = with_ha();
        fx.nodes[1].new_unhealthy = true;
        fx.cut = Some(("ha backups restore", after));
        let (cfg, st, clk) = setup(&format!("ha-cut-restore-{i}"));
        run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(fx.dead, "{after}");
        let p = st
            .ha_pending("DV-9")
            .expect("the marker says it was restoring");
        assert_eq!(p.stage, flynnos_mcp::fleet::state::HaStage::Restoring);
        assert!(st.ha_bad("DV-9", "0.1.8").is_some());
        fx.dead = false;
        fx.cut = None;
        later(&clk, 3);
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        let Outcome::Failed(w) = out(&r, "HA") else {
            panic!("{after}: {}", r.line())
        };
        assert!(w.contains("restored from backup"), "{after}: {w}");
        assert_eq!(ha_node(&fx).now.borrow().as_str(), "0.1.7", "{after}");
        assert!(st.ha_pending("DV-9").is_none(), "{after}");
        assert_eq!(fx.tickets.len(), 1, "{after}: one ticket");
        assert_eq!(fx.backups.len(), 1, "{after}");
        assert_core_untouched(&fx);
    }
}

#[test]
fn a_pending_marker_that_names_no_recorded_backup_is_ignored() {
    let mut fx = with_ha();
    let (cfg, st, clk) = setup("ha-forged-pending");
    std::fs::write(
        state_dir("ha-forged-pending").join("ha-pending-DV-9"),
        format!("{APP}\t0.1.7\t0.1.8\tf0000009\tupdating\t1\t0\t\t-\n"),
    )
    .unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    assert!(
        !fx.touched("HA", "f0000009"),
        "a forged slug reached the device"
    );
    assert!(!fx.touched("HA", "ha backups restore"));
}

#[test]
fn a_bad_version_that_cannot_be_written_down_stops_everything_and_says_so() {
    let mut fx = with_ha();
    fx.nodes[1].new_unhealthy = true;
    let (cfg, st, clk) = setup("ha-bad-unwritable");
    // a directory where the file would go: writing it fails
    std::fs::create_dir_all(state_dir("ha-bad-unwritable").join("ha-bad-DV-9-0.1.8")).unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Failed(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("COULD NOT WRITE DOWN"), "{w}");
    assert!(!fx.touched("HA", "ha backups restore"), "it went on");
    assert_eq!(fx.tickets.len(), 1);
    assert!(fx.tickets[0].1.contains("COULD NOT WRITE DOWN"));
    assert!(st.ha_pending("DV-9").is_some(), "the marker stays");
    assert!(r.halted);
}

#[test]
fn when_the_app_cannot_be_looked_at_nothing_is_restored_or_marked_bad() {
    // Kora cannot be read for this device: health is unknown, not failed
    let mut fx = with_ha();
    fx.nodes[1].hb_err = true;
    let (cfg, st, clk) = setup("ha-unknown-kora");
    for run in 1..=6 {
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(
            matches!(out(&r, "HA"), Outcome::Unreachable(_)),
            "run {run}: {}",
            r.line()
        );
        assert!(!r.halted, "run {run}: an unknown is not a failure");
        assert!(!fx.touched("HA", "ha backups restore"), "run {run}");
        if run < 6 {
            assert!(st.ha_bad("DV-9", "0.1.8").is_none(), "run {run}");
            assert_eq!(st.ha_pending("DV-9").unwrap().checks, run, "run {run}");
            assert!(fx.tickets.is_empty(), "run {run}");
        }
    }
    // after six runs in a row: a ticket, and the updater lets go
    assert_eq!(fx.tickets.len(), 1);
    assert!(fx.tickets[0].1.contains("health unknown"));
    assert!(st.ha_pending("DV-9").is_none());
    assert_eq!(
        ha_node(&fx).now.borrow().as_str(),
        "0.1.8",
        "the app was left as it is"
    );
    assert_eq!(ha_count(&fx, "ha addons update"), 1);
    // N5: the version is recorded as not to be started again by itself
    assert!(st.ha_bad("DV-9", "0.1.8").is_some());
}

#[test]
fn a_connection_that_breaks_after_the_update_is_settled_when_it_is_back() {
    let mut fx = with_ha();
    fx.nodes[1].drop_after_update = true;
    let (cfg, st, clk) = setup("ha-drop");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "HA"), Outcome::Unreachable(_)),
        "{}",
        r.line()
    );
    assert!(st.ha_pending("DV-9").is_some());
    assert!(!fx.touched("HA", "ha backups restore"));
    assert!(st.ha_bad("DV-9", "0.1.8").is_none());
    // back on the network
    fx.nodes[1].off = false;
    fx.nodes[1].drop_after_update = false;
    later(&clk, 1);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    assert!(st.ha_pending("DV-9").is_none());
    assert!(fx.tickets.is_empty());
    assert!(!fx.touched("HA", "ha backups restore"));
}

#[test]
fn a_restore_is_not_called_healthy_when_kora_shows_another_tentacle() {
    let mut fx = with_ha();
    fx.nodes[1].new_unhealthy = true;
    fx.nodes[1].hb_wrong_after_restore = true;
    let (cfg, st, clk) = setup("ha-restore-kora");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Failed(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("RESTORE ALSO FAILED"), "{w}");
    assert!(w.contains("Kora shows Tentacle 0.3.99"), "{w}");
}

#[test]
fn a_dry_run_changes_nothing_on_the_ha_device() {
    // the canary is already on the release, so the HA device is reached
    let mut fx = with_ha();
    fx.nodes[0] = Node::new("DV-1", "ARCADE", "linux", "aarch64", Some("0.3.22"));
    let (mut cfg, st, clk) = setup("ha-dry");
    cfg.dry_run = true;
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Waiting(_)), "{}", r.line());
    assert!(fx.backups.is_empty() && fx.retired.is_empty());
    assert!(!fx.touched("HA", "ha backups") && !fx.touched("HA", "ha addons update"));
}

#[test]
fn clean_up_deletes_only_its_own_old_backups_and_keeps_the_newest_three() {
    let mut fx = with_ha();
    let (cfg, st, clk) = setup("ha-cleanup");
    // four older backups of the updater's own, each with its record
    for (i, slug) in ["b0000a01", "b0000a02", "b0000a03", "b0000a04"]
        .iter()
        .enumerate()
    {
        let b = old_fleet_backup(slug, &format!("{}", i + 1));
        st.add_ha_backup(
            "DV-9",
            flynnos_mcp::fleet::state::HaBackup {
                slug: b.slug.clone(),
                at_ms: 100 * (i as i64 + 1),
                name: b.name.clone(),
            },
        )
        .unwrap();
        fx.backups.push(b);
    }
    // someone else's backups, left alone: a full backup; one that wears the
    // updater's name but has no record; one the (forged) record names but
    // whose real name differs; one with the right name and a record that
    // holds more than the app
    fx.backups.push(FBackup {
        slug: "f0000001".into(),
        name: "Full backup 2026-12-14 before SSH work".into(),
        typ: "full",
        addons: vec!["core_ssh".into(), APP.into()],
        version: "0.1.5".into(),
        folders: vec!["share", "ssl"],
        hass: true,
        created_ms: 0,
    });
    fx.backups.push(old_fleet_backup("f0000002", "9"));
    let mut forged = old_fleet_backup("f0000003", "8");
    forged.name = "Home Assistant Core 2026.12.2".into();
    forged.typ = "partial";
    fx.backups.push(forged);
    let mut more = old_fleet_backup("f0000004", "7");
    more.addons.push("core_mosquitto".into());
    fx.backups.push(more);
    for (slug, at, v) in [("f0000003", 50, "8"), ("f0000004", 60, "7")] {
        st.add_ha_backup(
            "DV-9",
            flynnos_mcp::fleet::state::HaBackup {
                slug: slug.into(),
                at_ms: at,
                name: old_fleet_backup(slug, v).name,
            },
        )
        .unwrap();
    }
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    let left: Vec<&str> = fx.backups.iter().map(|b| b.slug.as_str()).collect();
    // gone: the two oldest of its own; kept: the newest of its own, three in all
    for gone in ["b0000a01", "b0000a02"] {
        assert!(!left.contains(&gone), "{gone} should be deleted: {left:?}");
    }
    for kept in [
        "b0000a03", "b0000a04", "f0000001", "f0000002", "f0000003", "f0000004",
    ] {
        assert!(left.contains(&kept), "{kept} must stay: {left:?}");
    }
    // the new one is there, and the records are the newest three
    let rec: Vec<String> = st.ha_backups("DV-9").into_iter().map(|b| b.slug).collect();
    assert_eq!(rec.len(), 3, "{rec:?}");
    assert_eq!(rec[0], fx.backups.last().unwrap().slug);
    assert_eq!(&rec[1..], ["b0000a04", "b0000a03"]);
    // every removal named a backup the updater made and checked
    let removed: Vec<String> = fx
        .cmds("HA")
        .iter()
        .filter(|c| c.starts_with("ha backups remove"))
        .map(|c| c.to_string())
        .collect();
    assert_eq!(removed.len(), 2, "{removed:?}");
    assert!(removed.iter().all(|c| c.contains("b0000a0")));
    assert_core_untouched(&fx);
}

#[test]
fn a_forged_record_cannot_make_the_updater_delete_a_foreign_backup() {
    // a record file with lines that are not the updater's own is ignored
    let mut fx = with_ha();
    let (cfg, st, clk) = setup("ha-forged-record");
    for i in 0..5 {
        let slug = format!("b0000b0{i}");
        let b = old_fleet_backup(&slug, "1");
        st.add_ha_backup(
            "DV-9",
            flynnos_mcp::fleet::state::HaBackup {
                slug: b.slug.clone(),
                at_ms: 10 + i,
                name: b.name.clone(),
            },
        )
        .unwrap();
        // but the Supervisor holds someone else's backup under that slug
        let mut other = b;
        other.name = format!("Weekly backup {i}");
        fx.backups.push(other);
    }
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    assert_eq!(fx.backups.len(), 6, "nothing foreign was deleted");
    assert!(!fx.touched("HA", "ha backups remove"));
}

#[test]
fn a_leftover_question_is_retired_never_answered() {
    let mut fx = with_ha();
    fx.answer = Some(None); // open, no answer
    let (cfg, st, clk) = setup("ha-retire");
    st.set_ha_ask("DV-9", "0.1.8", "FT-9000").unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    assert_eq!(fx.retired.len(), 1);
    assert_eq!(fx.retired[0].0, "FT-9000");
    assert!(fx.retired[0].1.contains("no answer is needed"));
    assert!(
        st.ha_ask("DV-9", "0.1.8").is_none(),
        "the kept id is cleared"
    );
    // the update did not wait for it
    assert!(fx.touched("HA", "ha addons update"));
    // it is retired once
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(!matches!(out(&r, "HA"), Outcome::Failed(_)));
    assert_eq!(fx.retired.len(), 1);
}

#[test]
fn only_the_updaters_own_unanswered_question_is_retired() {
    // answered by Flynn: left as he left it
    let mut fx = with_ha();
    fx.answer = Some(Some("not now".into()));
    let (cfg, st, clk) = setup("ha-retire-answered");
    st.set_ha_ask("DV-9", "0.1.8", "FT-9000").unwrap();
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(fx.retired.is_empty(), "an answered question was touched");
    assert!(st.ha_ask("DV-9", "0.1.8").is_none());
    // an item the updater did not create (a forged state file pointing at it)
    let mut fx = with_ha();
    fx.answer = Some(None);
    fx.q_ours = false;
    let (cfg, st, clk) = setup("ha-retire-foreign");
    st.set_ha_ask("DV-9", "0.1.8", "FT-9000").unwrap();
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(fx.retired.is_empty(), "somebody else's item was touched");
    // an item of the updater's that is not an HA app question
    let mut fx = with_ha();
    fx.answer = Some(None);
    fx.q_subject = "Something else Flynn asked";
    let (cfg, st, clk) = setup("ha-retire-subject");
    st.set_ha_ask("DV-9", "0.1.8", "FT-9000").unwrap();
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(fx.retired.is_empty(), "an unrelated question was touched");
}

/// FT-1612: somebody closed it without an answer. Nothing is left to retire,
/// so the kept id goes, and the heartbeat alone speaks for the app again.
#[test]
fn a_leftover_question_closed_without_an_answer_is_forgotten() {
    let mut fx = with_ha();
    fx.answer = Some(None);
    fx.q_closed = true;
    fx.nodes[1].hb_tentacle = "0.3.22";
    let (cfg, st, clk) = setup("ha-closed-ask");
    st.set_ha_ask("DV-9", "0.1.8", "FT-9000").unwrap();
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(st.ha_ask("DV-9", "0.1.8").is_none());
    assert!(fx.retired.is_empty());
    fx.log.clear();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.done(), 2, "{}", r.line());
    assert!(fx.log.is_empty(), "{:?}", fx.log);
}

#[test]
fn an_approve_on_a_lookalike_question_changes_nothing() {
    // there is no approval step any more: an item that says approve does not
    // add or remove anything, and the backup still comes first
    let mut fx = with_ha();
    fx.answer = Some(Some("approve".into()));
    fx.q_ours = false;
    let (cfg, st, clk) = setup("ha-lookalike");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    assert!(ha_pos(&fx, "ha backups new") < ha_pos(&fx, "ha addons update"));
    assert!(fx.retired.is_empty());
}

// ---- FT-1287: the HA app is only current when its Tentacle is ----

// ---- FT-1419: a missing app image waits; only the paired app version is installed ----

#[test]
fn a_missing_app_image_waits_and_is_never_marked_bad() {
    let mut fx = with_ha();
    fx.nodes[1].image_code = "404";
    let (cfg, st, clk) = setup("ha-image-missing");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Waiting(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("not published yet"), "{w}");
    // nothing was asked of the app, nothing recorded, the rollout is not halted
    for what in [
        "ha backups",
        "ha addons update",
        "ha addons restart",
        "/options",
    ] {
        assert!(!fx.touched("HA", what), "{what}");
    }
    assert!(st.ha_bad("DV-9", "0.1.8").is_none());
    assert!(st.ha_pending("DV-9").is_none() && st.ha_attempt("DV-9", "0.1.8").is_none());
    assert!(!r.halted, "{}", r.line());
    // the image appears: the next run updates, with the usual backup first
    fx.nodes[1].image_code = "200";
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    assert!(ha_pos(&fx, "ha backups new") < ha_pos(&fx, "ha addons update"));
}

#[test]
fn an_image_that_cannot_be_checked_waits_too() {
    let mut fx = with_ha();
    fx.nodes[1].image_code = "000";
    let (cfg, st, clk) = setup("ha-image-unknown");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Waiting(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("cannot tell"), "{w}");
    assert!(!fx.touched("HA", "ha addons update") && !fx.touched("HA", "ha backups"));
    assert!(st.ha_bad("DV-9", "0.1.8").is_none());
}

#[test]
fn a_registry_refusal_waits_and_says_the_code() {
    for code in ["401", "503"] {
        let mut fx = with_ha();
        fx.nodes[1].image_code = code;
        let (cfg, st, clk) = setup(&format!("ha-image-{code}"));
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        let Outcome::Waiting(w) = out(&r, "HA") else {
            panic!("{}", r.line())
        };
        assert!(w.contains(&format!("registry answered {code}")), "{w}");
        assert!(!fx.touched("HA", "ha addons update") && !fx.touched("HA", "ha backups"));
        assert!(st.ha_bad("DV-9", "0.1.8").is_none());
        assert!(!r.halted);
    }
}

#[test]
fn a_wait_that_repeats_files_one_ticket_and_shows_when_it_began() {
    let mut fx = with_ha();
    fx.nodes[1].image_code = "404";
    let (cfg, st, clk) = setup("ha-wait-stuck");
    let mut last = String::new();
    for run in 1..=7usize {
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        let Outcome::Waiting(w) = out(&r, "HA") else {
            panic!("{}", r.line())
        };
        assert!(w.contains("since 1970-01-01 00:16Z"), "{w}");
        assert!(w.contains(&format!("run {run}")), "{w}");
        let n = fx
            .tickets
            .iter()
            .filter(|(k, _)| k.contains("ha-wait"))
            .count();
        // silent for five runs, exactly one ticket at the sixth, none after
        assert_eq!(n, usize::from(run >= 6), "run {run}");
        last = w;
    }
    assert!(last.contains("run 7"));
    let keys: std::collections::BTreeSet<_> = fx
        .tickets
        .iter()
        .filter(|(k, _)| k.contains("ha-wait"))
        .map(|(k, _)| k.clone())
        .collect();
    assert_eq!(keys.len(), 1, "{keys:?}");
    // the image appears: the wait is forgotten and the update goes ahead
    fx.nodes[1].image_code = "200";
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    assert!(st.note_ha_wait("DV-9", "image-missing-0.1.8", 5).unwrap().1 == 1);
}

#[test]
fn a_wait_whose_reason_keeps_changing_still_files_its_ticket() {
    let mut fx = with_ha();
    let (cfg, st, clk) = setup("ha-wait-alternating");
    for run in 1..=7usize {
        fx.nodes[1].image_code = ["401", "503", "000"][run % 3];
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        let Outcome::Waiting(w) = out(&r, "HA") else {
            panic!("{}", r.line())
        };
        assert!(w.contains(&format!("run {run}")), "{w}");
        let n = fx
            .tickets
            .iter()
            .filter(|(k, _)| k.contains("ha-wait"))
            .count();
        assert_eq!(n, usize::from(run >= 6), "run {run}");
    }
}

#[test]
fn a_store_newer_than_the_paired_app_version_waits() {
    // the store already lists 0.1.9; this release is paired with 0.1.8
    let mut fx = with_ha();
    fx.nodes[1].ha_latest = "0.1.9";
    let (cfg, st, clk) = setup("ha-store-newer");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Waiting(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("newer than") && w.contains("0.1.8"), "{w}");
    for what in ["ha backups", "ha addons update", "ghcr.io/"] {
        assert!(!fx.touched("HA", what), "{what}");
    }
    assert!(st.ha_bad("DV-9", "0.1.9").is_none());
    assert!(!r.halted, "{}", r.line());
}

#[test]
fn a_store_behind_the_paired_app_version_or_an_unreadable_pairing_waits() {
    let mut fx = with_ha();
    let (cfg, st, clk) = setup("ha-store-behind");
    let mut gh = Gh::good();
    gh.app_ver = "0.1.9"; // the store has only 0.1.8
    let r = run_once(&cfg, &mut fx, &gh, &clk, &st);
    let Outcome::Waiting(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("not yet at"), "{w}");
    assert!(!fx.touched("HA", "ha addons update") && !fx.touched("HA", "ha backups"));
    let mut fx = with_ha();
    let (cfg, st, clk) = setup("ha-pairing-unreadable");
    let mut gh = Gh::good();
    gh.app_ver = "";
    let r = run_once(&cfg, &mut fx, &gh, &clk, &st);
    let Outcome::Waiting(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("not known"), "{w}");
    assert!(!fx.touched("HA", "ha addons update") && !fx.touched("HA", "ha backups"));
}

#[test]
fn the_paired_version_with_its_image_updates_as_before() {
    let mut fx = with_ha();
    let (cfg, st, clk) = setup("ha-paired-normal");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    assert!(ha_pos(&fx, "ha backups new") < ha_pos(&fx, "ha backups info"));
    assert!(ha_pos(&fx, "ha backups info") < ha_pos(&fx, "ha addons update"));
    assert!(fx.touched("HA", "ghcr.io/"));
    assert_core_untouched(&fx);
}

fn ha_no_app_update(hb_tentacle: &'static str) -> Fx {
    let mut ha = Node::new("DV-9", "HA", "ha", "aarch64", None);
    ha.ha_latest = "0.1.7"; // the store has nothing newer than what is installed
    ha.hb_tentacle = hb_tentacle;
    *ha.now.borrow_mut() = "0.1.7".into();
    Fx::new(vec![
        Node::new("DV-1", "ARCADE", "linux", "aarch64", Some(OLD)),
        ha,
    ])
}

#[test]
fn an_ha_app_with_an_older_tentacle_is_waiting_not_current() {
    // the app is at its latest version but still bundles the previous Tentacle
    let mut fx = ha_no_app_update(OLD);
    let (cfg, st, clk) = setup("ha-old-tentacle");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Waiting(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("waiting for an app release"), "{w}");
    assert!(w.contains(OLD) && w.contains("0.3.22"), "{w}");
    // there is no app update: no backup, no update, no restart
    assert!(!fx.touched("HA", "ha backups"));
    assert!(!fx.touched("HA", "ha addons update"));
    assert!(!fx.touched("HA", "ha addons restart"));
}

#[test]
fn an_ha_app_running_the_release_or_newer_is_current() {
    for hb in ["0.3.22", "0.3.30"] {
        let mut fx = ha_no_app_update(hb);
        let (cfg, st, clk) = setup(&format!("ha-current-{hb}"));
        let mut gh = Gh::good();
        gh.app_ver = "0.1.7"; // the app is the one the release pairs with
        let r = run_once(&cfg, &mut fx, &gh, &clk, &st);
        assert_eq!(out(&r, "HA"), Outcome::Current, "{hb}: {}", r.line());
        assert!(!fx.touched("HA", "ha backups"));
    }
}

#[test]
fn an_unreadable_ha_tentacle_version_is_not_called_current() {
    let mut fx = ha_no_app_update("not-a-version");
    let (cfg, st, clk) = setup("ha-unreadable");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "HA"), Outcome::Unreachable(_)),
        "{}",
        r.line()
    );
    assert!(!fx.touched("HA", "ha addons update"));
}

#[test]
fn nixos_pins_builds_switches_and_commits_only_when_healthy() {
    let mut falcon = Node::new("DV-14", "Falcon", "nixos", "x86_64", Some(OLD));
    let mk = |n: Node| {
        Fx::new(vec![
            Node::new("DV-1", "ARCADE", "linux", "aarch64", Some(OLD)),
            n,
        ])
    };
    // clean and healthy
    let mut fx = mk(falcon.clone());
    let (cfg, st, clk) = setup("nix-ok");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "Falcon"), Outcome::Updated(_)),
        "{}",
        r.line()
    );
    let c = fx.cmds("Falcon");
    let at = |what: &str| {
        c.iter()
            .position(|x| x.contains(what))
            .unwrap_or_else(|| panic!("{what}"))
    };
    assert!(
        at("status --porcelain") < at("FLYNNOS_PIN_END")
            && at("FLYNNOS_PIN_END") < at("nixos-rebuild build")
    );
    assert!(at("nixos-rebuild build") < at("nixos-rebuild switch --flake"));
    assert!(at("nixos-rebuild switch --flake") < at("commit -q"));
    assert!(!c.iter().any(|x| x.contains("--switch-generation")));
    // both architectures' hashes are in the pin
    let pin = c.iter().find(|x| x.contains("FLYNNOS_PIN_END")).unwrap();
    assert!(
        pin.contains("x86_64-linux") && pin.contains("aarch64-linux") && pin.contains("0.3.22")
    );

    // Flynn's uncommitted edits: stop, tell him, change nothing
    falcon.dirty = " M configuration.nix\n";
    let mut fx = mk(falcon.clone());
    let (cfg, st, clk) = setup("nix-dirty");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "Falcon"), Outcome::Waiting(_)));
    assert!(!fx.touched("Falcon", "FLYNNOS_PIN_END"));
    assert_eq!(fx.tickets.len(), 1);
    assert!(!r.halted);

    // a build that refuses the hash changes nothing and is ticketed
    falcon.dirty = "";
    falcon.build_fails = true;
    let mut fx = mk(falcon.clone());
    let (cfg, st, clk) = setup("nix-build");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "Falcon"), Outcome::Failed(_)));
    assert!(!fx.touched("Falcon", "nixos-rebuild switch"));
    assert!(fx.touched("Falcon", "checkout -- tentacle-pin.json"));

    // unhealthy after the switch: switch --rollback, pin restored, no commit
    falcon.build_fails = false;
    falcon.broken = true;
    let mut fx = mk(falcon);
    let (cfg, st, clk) = setup("nix-rollback");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "Falcon"), Outcome::Failed(_)),
        "{}",
        r.line()
    );
    assert!(fx.touched("Falcon", "--switch-generation 41 "));
    assert!(!fx.touched("Falcon", "commit -q"));
    assert_eq!(fx.tickets.len(), 1);
}

// ---- review fixes: rollback only when it is safe ----

/// Was the Mac sent the rollback script? (`kickstart -k` alone does not say
/// so: the check of the log job may restart that job too.)
fn mac_rolled_back(fx: &Fx) -> bool {
    fx.touched("MAC", "no tentacle.prev to go back to")
}

fn rolled_back(fx: &Fx, name: &str) -> bool {
    fx.touched(name, LINUX_ROLLBACK)
}

#[test]
fn an_install_that_stops_before_tentacle_prev_is_not_rolled_back() {
    for kind in ["linux", "pikvm"] {
        let mut nodes = fleet();
        nodes[1].kind = if kind == "pikvm" { "pikvm" } else { "linux" };
        nodes[1].install_fails = true; // ARCADE: curl, checksum or pin refused
        // an old file from some earlier update must never go over the binary
        nodes[1].prev.replace("0.3.10".into());
        let mut fx = Fx::new(nodes);
        let (cfg, st, clk) = setup(&format!("noprev-{kind}"));
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(
            matches!(out(&r, "ARCADE"), Outcome::Failed(_)),
            "{kind}: {}",
            r.line()
        );
        assert!(!rolled_back(&fx, "ARCADE"), "{kind}: a rollback was sent");
        assert_eq!(
            *fx.nodes[1].now.borrow(),
            OLD,
            "{kind}: still the old binary"
        );
        assert_eq!(fx.tickets.len(), 1);
        assert!(fx.tickets[0].1.contains("nothing was changed"));
        assert!(st.pending("DV-1").is_none(), "nothing is left half done");
        assert!(r.halted);
    }
}

#[test]
fn a_stale_tentacle_prev_is_refused_not_put_over_the_binary() {
    // the connection broke mid-install and the new one is not healthy, so a
    // rollback is tried, but tentacle.prev is not the running version
    let mut nodes = fleet();
    nodes[1].lose_poll = true;
    nodes[1].keep_prev = true;
    nodes[1].broken = true;
    nodes[1].prev.replace("0.3.10".into());
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("staleprev");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Failed(why) = out(&r, "ARCADE") else {
        panic!("{}", r.line())
    };
    assert!(why.contains("RESTORE FAILED (exit 6)"), "{why}");
    assert_eq!(
        *fx.nodes[1].now.borrow(),
        "0.3.22",
        "the old file was not put over it"
    );
    assert!(fx.tickets[0].1.contains("RESTORE FAILED"));
    // and an install that did get past the copy is rolled back, guarded by the version
    let mut nodes = fleet();
    nodes[1].fail_after_prev = true;
    nodes[1].prev.replace("0.3.10".into());
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("afterprev");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "ARCADE"), Outcome::Failed(_)));
    assert!(rolled_back(&fx, "ARCADE"));
    assert!(
        fx.cmds("ARCADE")
            .iter()
            .any(|c| c.contains("'tentacle 0.3.21'"))
    );
    assert_eq!(*fx.nodes[1].now.borrow(), OLD);
}

// ---- review fixes: a device that goes off in the middle of an install ----

#[test]
fn a_device_that_goes_off_mid_install_is_settled_at_the_next_contact() {
    let mut nodes = fleet();
    nodes[1].drop_on_install = true; // ARCADE
    nodes[1].broken = true; // and the new one does not come up
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("midinstall");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "ARCADE"), Outcome::Waiting(_)),
        "{}",
        r.line()
    );
    assert!(
        st.pending("DV-1").is_some(),
        "the install start is recorded"
    );
    for n in ["NUC", "KVM", "SAW"] {
        assert!(fx.cmds(n).is_empty(), "{n} was touched");
    }

    // still off: the rollout does not move on to anything else
    fx.log.clear();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        r.refused.as_deref().unwrap_or("").contains("mid-install"),
        "{}",
        r.line()
    );
    for n in ["NUC", "KVM", "SAW"] {
        assert!(
            fx.cmds(n).is_empty(),
            "{n} was touched while ARCADE is unsettled"
        );
    }
    assert!(st.pending("DV-1").is_some());

    // back on, not healthy: the old one is put back, ticketed, halted
    fx.nodes[1].off = false;
    fx.nodes[1].drop_on_install = false;
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "ARCADE"), Outcome::Failed(_)),
        "{}",
        r.line()
    );
    assert!(rolled_back(&fx, "ARCADE"));
    assert_eq!(*fx.nodes[1].now.borrow(), OLD);
    assert_eq!(fx.tickets.len(), 1);
    assert!(st.pending("DV-1").is_none());
    assert!(
        st.halted(flynnos_mcp::fleet::release::Version(0, 3, 22))
            .is_some()
    );
    for n in ["NUC", "KVM", "SAW"] {
        assert!(fx.cmds(n).is_empty(), "{n} was touched");
    }
    // the next run does not try the halted version again
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(r.refused.unwrap().contains("halted"));
}

#[test]
fn a_device_that_went_off_mid_install_and_is_healthy_carries_on() {
    let mut nodes = fleet();
    nodes[1].drop_on_install = true;
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("midinstall-ok");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "ARCADE"), Outcome::Waiting(_)));
    fx.nodes[1].off = false;
    fx.nodes[1].drop_on_install = false;
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.refused, None, "{}", r.line());
    assert_eq!(out(&r, "ARCADE"), Outcome::Current);
    assert!(!rolled_back(&fx, "ARCADE"));
    assert!(matches!(out(&r, "NUC"), Outcome::Updated(_)));
    assert!(st.pending("DV-1").is_none());
}

#[test]
fn a_failed_nixos_rollback_is_ticketed_and_the_pin_is_restored_either_way() {
    let mut falcon = Node::new("DV-14", "Falcon", "nixos", "x86_64", Some(OLD));
    falcon.broken = true;
    falcon.rollback_fails = true;
    let mut fx = Fx::new(vec![
        Node::new("DV-1", "ARCADE", "linux", "aarch64", Some(OLD)),
        falcon,
    ]);
    let (cfg, st, clk) = setup("nix-rbfail");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "Falcon"), Outcome::Failed(_)),
        "{}",
        r.line()
    );
    assert_eq!(fx.tickets.len(), 2, "the failure and the failed rollback");
    assert!(fx.tickets.iter().any(|t| t.0.contains("rollback-failed")));
    // the script restores the pin on every exit: no `set -e`, checkout runs after
    let rb = fx
        .cmds("Falcon")
        .into_iter()
        .find(|c| c.contains("--switch-generation"))
        .unwrap()
        .to_owned();
    assert!(!rb.contains("set -e"));
    assert!(
        rb.find("--switch-generation").unwrap() < rb.find("checkout -- tentacle-pin.json").unwrap()
    );
}

// ---- review fixes: the tag is trusted by commit ----

#[test]
fn the_checks_all_use_the_one_commit_the_tag_resolved_to() {
    let gh = Gh::good();
    let mut fx = Fx::new(fleet());
    let (cfg, st, clk) = setup("sha-once");
    let r = run_once(&cfg, &mut fx, &gh, &clk, &st);
    assert_eq!(r.refused, None);
    let shas = gh.shas.borrow();
    // on-main check, three attestations, install.sh at the tag
    assert!(shas.len() >= 5, "{shas:?}");
    assert!(shas.iter().all(|s| s == SHA), "{shas:?}");
}

#[test]
fn a_tag_that_moves_during_the_checks_is_refused() {
    let gh = Gh {
        moves: true,
        ..Gh::good()
    };
    let mut fx = Fx::new(fleet());
    let (cfg, st, clk) = setup("sha-moves");
    let r = run_once(&cfg, &mut fx, &gh, &clk, &st);
    assert!(r.refused.unwrap().contains("moved"), "refused");
    assert!(fx.log.is_empty(), "a device was touched");
}

#[test]
fn a_begun_app_update_is_settled_even_when_another_device_halted_the_release() {
    for bad in [false, true] {
        let mut fx = with_ha();
        fx.nodes[1].new_unhealthy = bad;
        fx.cut = Some(("ha addons update", true));
        let (cfg, st, clk) = setup(&format!("ha-halted-settle-{bad}"));
        run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(fx.dead, "{bad}");
        assert!(st.ha_pending("DV-9").is_some(), "{bad}: marker");
        // another device failed meanwhile: the release is halted
        st.halt(
            flynnos_mcp::fleet::release::Version(0, 3, 22),
            "NUC failed; the rollout is halted",
        )
        .unwrap();
        fx.dead = false;
        fx.cut = None;
        later(&clk, 3);
        let arcade_before = fx.cmds("ARCADE").len();
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(r.refused.as_deref().unwrap().contains("halted"), "{bad}");
        assert!(st.ha_pending("DV-9").is_none(), "{bad}: marker left");
        if bad {
            let Outcome::Failed(w) = out(&r, "HA") else {
                panic!("{bad}: {}", r.line())
            };
            assert!(w.contains("restored from backup"), "{bad}: {w}");
            assert_eq!(ha_node(&fx).now.borrow().as_str(), "0.1.7");
            assert!(st.ha_bad("DV-9", "0.1.8").is_some());
            assert_eq!(fx.tickets.len(), 1);
        } else {
            assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
            assert_eq!(ha_node(&fx).now.borrow().as_str(), "0.1.8");
            assert!(!fx.touched("HA", "ha backups restore"));
        }
        // nothing else was touched while the release stays halted
        assert_eq!(fx.cmds("ARCADE").len(), arcade_before, "{bad}");
        assert!(
            st.halted(flynnos_mcp::fleet::release::Version(0, 3, 22))
                .is_some()
        );
        assert_core_untouched(&fx);
    }
}

/// Cut the first run right after the update command (the marker is written
/// and the app is on the new version); the process comes back.
fn cut_after_update(fx: &mut Fx, tag: &str) -> (Config, State, Clk) {
    fx.cut = Some(("ha addons update", true));
    let (cfg, st, clk) = setup(tag);
    run_once(&cfg, fx, &Gh::good(), &clk, &st);
    assert!(fx.dead, "{tag}: the cut did not happen");
    assert!(st.ha_pending("DV-9").is_some(), "{tag}: no marker");
    fx.dead = false;
    fx.cut = None;
    (cfg, st, clk)
}

#[test]
fn an_app_changed_by_something_else_is_never_restored_over() {
    // N1 A: a third version, put there by hand while the marker waited
    let mut fx = with_ha();
    fx.nodes[1].new_unhealthy = true;
    let (cfg, st, clk) = cut_after_update(&mut fx, "ha-odd");
    ha_node(&fx).now.replace("0.1.9".into());
    later(&clk, 1);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Waiting(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("changed by something else"), "{w}");
    assert!(!fx.touched("HA", "ha backups restore"));
    assert_eq!(ha_node(&fx).now.borrow().as_str(), "0.1.9");
    assert!(st.ha_pending("DV-9").is_none());
    assert_eq!(fx.tickets.len(), 1);
    assert!(fx.tickets[0].1.contains("Nothing was restored"));
    assert_core_untouched(&fx);
}

#[test]
fn a_restoring_marker_over_a_third_version_restores_nothing() {
    let mut fx = with_ha();
    fx.nodes[1].new_unhealthy = true;
    fx.cut = Some(("ha backups restore", false));
    let (cfg, st, clk) = setup("ha-odd-restoring");
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(fx.dead);
    assert_eq!(
        st.ha_pending("DV-9").unwrap().stage,
        flynnos_mcp::fleet::state::HaStage::Restoring
    );
    fx.dead = false;
    fx.cut = None;
    ha_node(&fx).now.replace("0.1.9".into());
    later(&clk, 1);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Waiting(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    // a restore was begun: "nothing was restored" is not known
    assert!(
        w.contains("may not have run") && w.contains(IF_WAITING),
        "{w}"
    );
    assert!(!w.contains("nothing restored"), "{w}");
    let body = &fx.tickets.last().unwrap().1;
    assert!(body.contains("may not have run"), "{body}");
    assert!(!body.contains("Nothing was restored"), "{body}");
    assert_eq!(ha_node(&fx).now.borrow().as_str(), "0.1.9");
    assert!(!*ha_node(&fx).restored.borrow());
    assert!(st.ha_pending("DV-9").is_none());
}

#[test]
fn a_bad_backup_after_a_restore_was_begun_does_not_say_the_app_was_left_alone() {
    let mut fx = with_ha();
    fx.nodes[1].new_unhealthy = true;
    fx.cut = Some(("ha backups restore", false));
    let (cfg, st, clk) = setup("ha-recheck-restoring");
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    fx.dead = false;
    fx.cut = None;
    fx.backups[0].typ = "full";
    later(&clk, 1);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Failed(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("NOT RESTORED this time"), "{w}");
    assert!(
        w.contains("may not have run") && w.contains(IF_WAITING),
        "{w}"
    );
    assert!(!w.contains("left as it is"), "{w}");
    let body = &fx.tickets.last().unwrap().1;
    assert!(!body.contains("left as it is"), "{body}");
}

#[test]
fn an_old_version_still_booting_is_waited_for_not_restored_over() {
    // N1 B: back on the old version after a reboot, still starting; the
    // update never took, so it is simply tried again with the same backup
    let mut fx = with_ha();
    let (cfg, st, clk) = cut_after_update(&mut fx, "ha-booting");
    ha_node(&fx).now.replace("0.1.7".into());
    *ha_node(&fx).booting.borrow_mut() = 3;
    later(&clk, 1);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    assert!(!fx.touched("HA", "ha backups restore"));
    assert_eq!(ha_node(&fx).now.borrow().as_str(), "0.1.8");
    // N4: the backup that was made is used again; no second one, no try spent
    assert_eq!(fx.backups.len(), 1);
    assert_eq!(ha_count(&fx, "ha backups new"), 1);
    assert!(st.ha_pending("DV-9").is_none());
    assert_core_untouched(&fx);
}

#[test]
fn an_old_version_that_stays_down_is_unknown_then_ticketed_once_and_not_started_again() {
    let mut fx = with_ha();
    let (cfg, st, clk) = cut_after_update(&mut fx, "ha-from-down");
    ha_node(&fx).now.replace("0.1.7".into());
    fx.nodes[1].from_down = true;
    // the run that was cut off counted as the first unknown
    for run in 1..=5 {
        later(&clk, 1);
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(
            matches!(out(&r, "HA"), Outcome::Unreachable(_)),
            "run {run}: {}",
            r.line()
        );
        assert!(!fx.touched("HA", "ha backups restore"), "run {run}");
    }
    assert_eq!(fx.tickets.len(), 1);
    assert!(st.ha_bad("DV-9", "0.1.8").is_some());
    // N5: it does not begin the whole flow again by itself
    let updates = ha_count(&fx, "ha addons update");
    let news = ha_count(&fx, "ha backups new");
    later(&clk, 5);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Waiting(_)), "{}", r.line());
    assert_eq!(ha_count(&fx, "ha addons update"), updates);
    assert_eq!(ha_count(&fx, "ha backups new"), news);
    assert_eq!(fx.tickets.len(), 1);
}

#[test]
fn a_restoring_marker_on_a_healthy_old_version_is_not_restored_again() {
    // N1 C: the restore worked, the run was cut off before it was written down
    let mut fx = with_ha();
    fx.nodes[1].new_unhealthy = true;
    fx.cut = Some(("ha backups restore", true));
    let (cfg, st, clk) = setup("ha-restore-once");
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(fx.dead);
    let restores = ha_count(&fx, "ha backups restore");
    assert_eq!(restores, 1);
    fx.dead = false;
    fx.cut = None;
    later(&clk, 1);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Failed(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("nothing was restored again"), "{w}");
    assert_eq!(ha_count(&fx, "ha backups restore"), restores);
    assert_eq!(ha_node(&fx).now.borrow().as_str(), "0.1.7");
    assert!(st.ha_pending("DV-9").is_none());
    assert_eq!(fx.tickets.len(), 1);
}

#[test]
fn the_backup_is_read_again_before_any_restore() {
    let mut fx = with_ha();
    fx.nodes[1].new_unhealthy = true;
    let (cfg, st, clk) = cut_after_update(&mut fx, "ha-recheck");
    // the backup changed on the device since it was made
    fx.backups[0].typ = "full";
    later(&clk, 1);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Failed(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("NOT RESTORED"), "{w}");
    assert!(!fx.touched("HA", "ha backups restore"));
    assert_eq!(fx.tickets.len(), 1);
    assert!(st.ha_pending("DV-9").is_none());
}

#[test]
fn a_begun_app_update_is_settled_when_github_is_down() {
    // N2: before the release is read, on every run
    let mut fx = with_ha();
    let (cfg, st, clk) = cut_after_update(&mut fx, "ha-gh-down");
    let mut gh = Gh::good();
    gh.down = true;
    later(&clk, 1);
    let r = run_once(&cfg, &mut fx, &gh, &clk, &st);
    assert!(
        r.refused
            .as_deref()
            .unwrap()
            .contains("cannot list releases")
    );
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    assert!(st.ha_pending("DV-9").is_none());
    assert_eq!(ha_node(&fx).now.borrow().as_str(), "0.1.8");
}

#[test]
fn a_failed_settle_halts_the_release_and_says_the_rollout_is_halted() {
    let mut fx = with_ha();
    fx.nodes[1].new_unhealthy = true;
    let (cfg, st, clk) = cut_after_update(&mut fx, "ha-settle-halts");
    later(&clk, 1);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Failed(_)), "{}", r.line());
    assert!(r.halted);
    assert!(
        st.halted(flynnos_mcp::fleet::release::Version(0, 3, 22))
            .is_some()
    );
    assert_eq!(ha_node(&fx).now.borrow().as_str(), "0.1.7");
}

#[test]
fn kora_lagging_never_rolls_back_a_working_app() {
    // N3: the Supervisor shows the new version started; Kora has no heartbeat
    let mut fx = with_ha();
    fx.nodes[1].hb_mode = "none_on_new";
    let (cfg, st, clk) = setup("ha-kora-lag");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "HA"), Outcome::Unreachable(_)),
        "{}",
        r.line()
    );
    assert!(!r.halted);
    assert!(!fx.touched("HA", "ha backups restore"));
    assert!(st.ha_bad("DV-9", "0.1.8").is_none());
    assert!(st.ha_pending("DV-9").is_some());
    assert_eq!(ha_node(&fx).now.borrow().as_str(), "0.1.8");
    // Kora is back
    fx.nodes[1].hb_mode = "";
    later(&clk, 1);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
}

#[test]
fn a_restore_without_an_earlier_heartbeat_says_the_tentacle_check_was_skipped() {
    let mut fx = with_ha();
    fx.nodes[1].hb_mode = "none_on_old";
    fx.nodes[1].new_unhealthy = true;
    let (cfg, st, clk) = setup("ha-no-hb-before");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Failed(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("restored from backup"), "{w}");
    assert!(w.contains("NOT checked"), "{w}");
    assert_eq!(ha_node(&fx).now.borrow().as_str(), "0.1.7");
    assert!(fx.tickets[0].1.contains("NOT checked"));
    let _ = st;
}

#[test]
fn a_backup_from_hours_ago_is_not_reused_a_recent_one_is() {
    // N4: cut right after `ha backups new` (nothing recorded yet)
    for (hours, backups) in [(1, 1usize), (5, 2)] {
        let mut fx = with_ha();
        fx.cut = Some(("ha backups new", true));
        let (cfg, st, clk) = setup(&format!("ha-reuse-{hours}"));
        run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(fx.dead);
        fx.dead = false;
        fx.cut = None;
        later(&clk, hours);
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(
            matches!(out(&r, "HA"), Outcome::Updated(_)),
            "{hours}: {}",
            r.line()
        );
        assert_eq!(fx.backups.len(), backups, "{hours}");
        assert_eq!(ha_count(&fx, "ha backups new"), backups, "{hours}");
    }
}

#[test]
fn a_failed_settle_with_github_down_still_halts_the_release_when_it_is_back() {
    // S1: the halt is not lost because the release could not be read
    let mut fx = with_ha();
    fx.nodes[1].new_unhealthy = true;
    let (cfg, st, clk) = cut_after_update(&mut fx, "ha-halt-pending");
    let mut gh = Gh::good();
    gh.down = true;
    later(&clk, 1);
    let r = run_once(&cfg, &mut fx, &gh, &clk, &st);
    assert!(
        r.refused
            .as_deref()
            .unwrap()
            .contains("cannot list releases")
    );
    assert!(matches!(out(&r, "HA"), Outcome::Failed(_)), "{}", r.line());
    assert!(st.halt_pending().is_some());
    // run 2: GitHub is back; the release is halted and nothing rolls out
    let updates = ha_count(&fx, "ha addons update");
    let news = ha_count(&fx, "ha backups new");
    let arcade = fx.cmds("ARCADE").len();
    later(&clk, 1);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        r.refused.as_deref().unwrap().contains("halted"),
        "{}",
        r.line()
    );
    assert!(
        st.halted(flynnos_mcp::fleet::release::Version(0, 3, 22))
            .is_some()
    );
    assert!(st.halt_pending().is_none());
    assert_eq!(ha_count(&fx, "ha addons update"), updates);
    assert_eq!(ha_count(&fx, "ha backups new"), news);
    assert_eq!(fx.cmds("ARCADE").len(), arcade);
}

#[test]
fn out_of_tries_means_no_reuse_even_of_a_good_backup() {
    // S2: the tries are checked before a backup is reused
    let mut fx = with_ha();
    let (cfg, st, clk) = setup("ha-max-reuse");
    let name = flynnos_mcp::fleet::script::ha_backup_name("0.1.7", "0.1.8", NONCE).unwrap();
    st.set_ha_attempt(
        "DV-9",
        "0.1.8",
        &HaAttempt {
            nonce: NONCE.into(),
            attempts: 3,
            last_ms: clk.0.get(),
            starts: 0,
            start_ms: 0,
        },
    )
    .unwrap();
    fx.backups.push(FBackup {
        slug: "c0000001".into(),
        name,
        typ: "partial",
        addons: vec![APP.into()],
        version: "0.1.7".into(),
        folders: vec![],
        hass: false,
        created_ms: clk.0.get(),
    });
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Unreachable(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("gave up"), "{w}");
    assert!(!fx.touched("HA", "ha addons update"));
}

#[test]
fn a_backup_is_judged_by_its_own_date_not_by_the_try_time() {
    // S2: the try is recent but the backup's own date is 5 hours old
    let mut fx = with_ha();
    let (cfg, st, clk) = setup("ha-own-date");
    let name = flynnos_mcp::fleet::script::ha_backup_name("0.1.7", "0.1.8", NONCE).unwrap();
    st.set_ha_attempt(
        "DV-9",
        "0.1.8",
        &HaAttempt {
            nonce: NONCE.into(),
            attempts: 1,
            last_ms: clk.0.get() - 2 * 60 * 60 * 1000,
            starts: 0,
            start_ms: 0,
        },
    )
    .unwrap();
    fx.backups.push(FBackup {
        slug: "c0000001".into(),
        name,
        typ: "partial",
        addons: vec![APP.into()],
        version: "0.1.7".into(),
        folders: vec![],
        hass: false,
        created_ms: clk.0.get() - 5 * 60 * 60 * 1000,
    });
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    assert_eq!(
        ha_count(&fx, "ha backups new"),
        1,
        "the old one was not reused"
    );
}

// ---- the Macs (FT-1380) ----

const MAC_OLD: &str = "0.3.2";

fn with_mac(f: impl FnOnce(&mut Node)) -> Fx {
    let mut mac = Node::new("DV-7", "MAC", "mac", "arm64", Some(MAC_OLD));
    f(&mut mac);
    Fx::new(vec![
        Node::new("DV-1", "ARCADE", "linux", "aarch64", Some(OLD)),
        mac,
    ])
}

/// FT-1863: the new version is up and heard, but the log job writes nothing.
#[test]
fn a_mac_whose_log_job_writes_nothing_is_put_back() {
    let mut fx = with_mac(|m| m.log_job_dead = true);
    let (cfg, st, clk) = setup("mac-logjob");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Failed(why) = out(&r, "MAC") else {
        panic!("{}", r.line())
    };
    assert!(why.contains("the log job writes nothing"), "{why}");
    assert!(why.contains("restored"), "{why}");
}

/// FT-1863: a log job that was broken before the update (or a Mac without
/// one) rolls nothing back and halts nothing.
#[test]
fn a_log_job_that_was_broken_before_keeps_the_new_version() {
    let mut fx = with_mac(|m| m.log_job_broken = true);
    let (cfg, st, clk) = setup("mac-logjob-before");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(
        out(&r, "MAC"),
        Outcome::Updated(MAC_OLD.into()),
        "{}",
        r.line()
    );
    assert!(!mac_rolled_back(&fx));
    assert!(st.halted_mac(v(22)).is_none() && st.pending("DV-7").is_none());
    assert!(
        fx.tickets
            .iter()
            .any(|t| t.1.starts_with("MAC: the log job does not write")),
        "{:?}",
        fx.tickets
    );
    // asked before the install and after it
    let cmds = fx.cmds("MAC");
    let at = |w: &str| cmds.iter().position(|c| c.contains(w)).unwrap();
    assert!(at("FLEET_OSLOG") < at("shasum -a 256 -c --strict"));
}

/// FT-1880: a check that could not be asked is not a broken job. Nothing
/// then says whose fault a silent job is, before or after the install.
#[test]
fn a_log_job_check_that_could_not_be_asked_is_not_called_broken() {
    let mut fx = with_mac(|m| {
        m.log_job_unasked = Some(MAC_OLD);
        m.log_job_dead = true;
    });
    let (cfg, st, clk) = setup("mac-logjob-unasked");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "MAC"), Outcome::Updated(_)),
        "{}",
        r.line()
    );
    assert!(!mac_rolled_back(&fx));
    let body = |fx: &Fx, s: &str| {
        fx.tickets
            .iter()
            .find(|t| t.1.starts_with(&format!("MAC: {s}\n")))
            .unwrap_or_else(|| panic!("{:?}", fx.tickets))
            .1
            .clone()
    };
    let t = body(&fx, "the log job does not write");
    assert!(
        t.contains("not known whether the update broke it") && !t.contains("did not break it"),
        "{t}"
    );

    // and the other way round: broken before, not asked after
    let mut fx = with_mac(|m| {
        m.log_job_broken = true;
        m.log_job_unasked = Some("0.3.22");
    });
    let (cfg, st, clk) = setup("mac-logjob-unasked-after");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "MAC"), Outcome::Updated(_)),
        "{}",
        r.line()
    );
    let t = body(&fx, "the log job could not be checked");
    assert!(t.contains("did not break it"), "{t}");
}

/// The same where the install's result was lost and the Mac is judged by its
/// health.
#[test]
fn a_broken_log_job_does_not_undo_a_mac_whose_result_was_lost() {
    let mut fx = with_mac(|m| {
        m.log_job_broken = true;
        m.lose_poll = true;
    });
    let (cfg, st, clk) = setup("mac-logjob-lost");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "MAC"), Outcome::Updated(_)),
        "{}",
        r.line()
    );
    assert!(!mac_rolled_back(&fx));
    assert!(st.halted_mac(v(22)).is_none());
}

fn mac_install_cmd(fx: &Fx) -> Option<String> {
    fx.cmds("MAC")
        .into_iter()
        .find(|c| c.contains("shasum -a 256 -c --strict"))
        .map(str::to_owned)
}

#[test]
fn a_mac_is_updated_after_the_canary_with_the_mac_build_and_no_linux_tools() {
    let mut fx = with_mac(|_| {});
    let (cfg, st, clk) = setup("mac-ok");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.refused, None, "{}", r.line());
    assert_eq!(out(&r, "ARCADE"), Outcome::Updated(OLD.into()));
    assert_eq!(
        out(&r, "MAC"),
        Outcome::Updated(MAC_OLD.into()),
        "{}",
        r.line()
    );
    let canary = fx
        .log
        .iter()
        .position(|(n, c)| n == "ARCADE" && c.contains("sha256sum -c --strict"))
        .unwrap();
    let mac = fx
        .log
        .iter()
        .position(|(n, c)| n == "MAC" && c.contains("shasum -a 256 -c --strict"))
        .unwrap();
    assert!(canary < mac, "ARCADE is the canary");
    let install = mac_install_cmd(&fx).unwrap();
    assert!(install.contains("aarch64-apple-darwin"));
    assert!(install.contains("macos/install.sh") && install.contains("--attested-elsewhere"));
    assert!(install.contains("tentacle.prev"), "the old program is kept");
    // (the shared first look is the one command every device gets, read only)
    for c in fx
        .cmds("MAC")
        .into_iter()
        .filter(|c| !c.contains("echo \"arch="))
    {
        for bad in ["systemctl", "sha256sum", "journalctl"] {
            assert!(!c.contains(bad), "{bad}");
        }
    }
    assert!(st.pending("DV-7").is_none());
    assert!(fx.tickets.is_empty());
}

fn nuc_after_a_mac(off: bool) -> Node {
    let mut nuc = Node::new("DV-9", "NUC", "linux", "x86_64", Some(OLD));
    nuc.off = off;
    nuc
}

#[test]
fn a_mac_that_went_bad_is_put_back_proven_ticketed_and_halts_only_the_macs() {
    // a Linux device that is off (so it is not updated yet) comes after the Mac
    let mut fx = with_mac(|m| {
        *m.now.borrow_mut() = OLD.into();
        m.broken = true;
    });
    fx.nodes.push(nuc_after_a_mac(true));
    let (cfg, st, clk) = setup("mac-broken");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Failed(w) = out(&r, "MAC") else {
        panic!("{}", r.line());
    };
    assert!(w.contains("restored:"), "{w}");
    assert!(!r.halted, "a Mac failure does not halt the Linux devices");
    let t = fx
        .tickets
        .iter()
        .find(|t| t.1.contains("update of MAC failed"))
        .unwrap();
    assert!(t.1.contains("Only the Macs are halted") && t.1.contains("halted-mac-0.3.22"));
    assert!(!t.1.contains("rollout of 0.3.22 is halted"), "{}", t.1);
    assert!(mac_rolled_back(&fx));
    assert_eq!(*fx.nodes[1].now.borrow(), OLD, "the old program is back");
    assert!(
        fx.tickets
            .iter()
            .any(|t| t.1.contains("update of MAC failed"))
    );
    assert!(st.pending("DV-7").is_none());
    let v = flynnos_mcp::fleet::release::Version(0, 3, 22);
    assert!(st.halted(v).is_none());
    assert!(st.halted_mac(v).is_some());
    // the Linux device is still tried (and the next run is not refused)
    assert!(matches!(out(&r, "NUC"), Outcome::Waiting(_)));
    fx.nodes[2].off = false;
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.refused, None, "{}", r.line());
    assert!(
        matches!(out(&r, "NUC"), Outcome::Updated(_)),
        "{}",
        r.line()
    );
    let Outcome::Waiting(w) = out(&r, "MAC") else {
        panic!("{}", r.line());
    };
    assert!(w.contains("halted"), "{w}");
}

#[test]
fn a_mac_that_could_not_be_put_back_waits_with_a_ticket_and_freezes_nobody() {
    let mut fx = with_mac(|m| {
        *m.now.borrow_mut() = OLD.into();
        m.broken = true;
        m.rollback_fails = true;
    });
    fx.nodes.push(nuc_after_a_mac(false));
    let (cfg, st, clk) = setup("mac-restore-fails");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Failed(w) = out(&r, "MAC") else {
        panic!("{}", r.line());
    };
    assert!(
        w.contains("RESTORE FAILED") && !w.contains("restored:"),
        "{w}"
    );
    assert!(!r.halted);
    assert!(
        matches!(out(&r, "NUC"), Outcome::Updated(_)),
        "{}",
        r.line()
    );
    assert!(
        st.pending_devices().is_empty(),
        "nothing keeps the fleet waiting"
    );
    assert!(
        fx.tickets
            .iter()
            .any(|t| t.1.contains("update of MAC failed"))
    );
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.refused, None, "{}", r.line());
}

#[test]
fn nothing_that_happens_before_the_switch_is_rolled_back_or_ticketed() {
    // curl's 7 (a Wi-Fi drop), a refusal by install.sh before its switch, and a
    // cut connection: the old program is still running, so nothing is put back
    for case in ["curl7", "installer-refused", "line-dropped"] {
        let mut fx = with_mac(|m| match case {
            "curl7" => m.install_exit = 7,
            "installer-refused" => m.fail_after_prev = true,
            _ => m.break_conn = true,
        });
        let (cfg, st, clk) = setup(&format!("mac-presswitch-{case}"));
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        let Outcome::Waiting(w) = out(&r, "MAC") else {
            panic!("{case}: {}", r.line());
        };
        assert!(w.contains("nothing was changed"), "{case}: {w}");
        assert!(fx.tickets.is_empty(), "{case}: no ticket");
        assert!(!r.halted && r.failed() == 0, "{case}");
        assert!(!mac_rolled_back(&fx), "{case}: no rollback");
        assert!(
            st.halted_mac(flynnos_mcp::fleet::release::Version(0, 3, 22))
                .is_none()
        );
        assert!(st.pending("DV-7").is_none(), "{case}");
        // and a dropped line first waits for a running installer to finish
        if case == "line-dropped" {
            assert!(fx.touched("MAC", "pgrep -f"));
        }
    }
}

#[test]
fn a_switch_that_then_failed_is_put_back() {
    let mut fx = with_mac(|m| {
        *m.now.borrow_mut() = OLD.into();
        m.switch_then_fail = true;
    });
    let (cfg, st, clk) = setup("mac-switch-fail");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Failed(w) = out(&r, "MAC") else {
        panic!("{}", r.line());
    };
    assert!(w.contains("restored:"), "{w}");
    assert_eq!(*fx.nodes[1].now.borrow(), OLD);
    assert!(!r.halted);
}

#[test]
fn a_mac_without_a_password_free_admin_right_is_left_alone_with_a_plain_ticket() {
    let mut fx = with_mac(|m| m.no_sudo = true);
    let (cfg, st, clk) = setup("mac-nosudo");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Waiting(w) = out(&r, "MAC") else {
        panic!("{}", r.line());
    };
    assert!(w.contains("hand update"), "{w}");
    assert!(!r.halted);
    assert!(mac_install_cmd(&fx).is_none(), "nothing was run");
    assert_eq!(fx.tickets.len(), 1);
    let (key, text) = &fx.tickets[0];
    assert!(key.contains("hand"));
    assert!(text.contains("Nothing was installed") && text.contains("sudo bash install.sh"));
    assert!(text.contains("the updater does neither"));
    // no sudoers change was ever sent
    assert!(fx.cmds("MAC").iter().all(|c| !c.contains("sudoers")));
}

#[test]
fn a_mac_on_battery_waits_and_nothing_starts() {
    let mut fx = with_mac(|m| m.on_battery = true);
    let (cfg, st, clk) = setup("mac-battery");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Waiting(w) = out(&r, "MAC") else {
        panic!("{}", r.line());
    };
    assert!(w.contains("battery"), "{w}");
    assert!(mac_install_cmd(&fx).is_none());
    assert!(fx.tickets.is_empty() && !r.halted);
    assert!(st.pending("DV-7").is_none());
}

#[test]
fn an_asleep_mac_is_waiting_not_a_failure() {
    let mut fx = with_mac(|m| m.off = true);
    let (cfg, st, clk) = setup("mac-asleep");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Waiting(w) = out(&r, "MAC") else {
        panic!("{}", r.line());
    };
    assert!(w.contains("off (") || w.contains("asleep or away"), "{w}");
    assert_eq!(r.failed(), 0);
    assert!(fx.tickets.is_empty());
}

#[test]
fn a_mac_that_falls_asleep_mid_install_is_settled_later_and_holds_nobody_back() {
    let mut nuc = Node::new("DV-9", "NUC", "linux", "x86_64", Some(OLD));
    nuc.off = true;
    let mut fx = with_mac(|m| m.drop_on_install = true);
    fx.nodes.push(nuc);
    let (cfg, st, clk) = setup("mac-midinstall");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "MAC"), Outcome::Waiting(_)),
        "{}",
        r.line()
    );
    assert_eq!(st.pending_devices(), ["DV-7"]);
    assert!(fx.tickets.is_empty() && !r.halted);
    // still asleep at the next run: the NUC (back on) is not held up by it
    fx.nodes[2].off = false;
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.refused, None, "{}", r.line());
    assert!(
        matches!(out(&r, "NUC"), Outcome::Updated(_)),
        "{}",
        r.line()
    );
    assert!(matches!(out(&r, "MAC"), Outcome::Waiting(_)));
    // awake and healthy on the new version: settled
    fx.nodes[1].off = false;
    fx.nodes[1].drop_on_install = false;
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.refused, None, "{}", r.line());
    assert_eq!(out(&r, "MAC"), Outcome::Current);
    assert!(st.pending("DV-7").is_none());
}

#[test]
fn a_device_that_reports_a_version_is_never_called_not_installed() {
    // Linux: the probe finds nothing, Kora hears 0.3.2
    let mut odd = Node::new("DV-4", "ODD", "linux", "aarch64", None);
    odd.hb_tentacle = "0.3.2";
    let mut fx = Fx::new(vec![
        Node::new("DV-1", "ARCADE", "linux", "aarch64", Some(OLD)),
        odd,
        Node::new("DV-3", "BARE", "linux", "aarch64", None),
    ]);
    let (cfg, st, clk) = setup("hb-not-installed");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Waiting(w) = out(&r, "ODD") else {
        panic!("{}", r.line());
    };
    assert!(
        w.contains("needs a hand update") && w.contains("0.3.2"),
        "{w}"
    );
    assert!(!w.contains("not installed"));
    // and only a device that Kora does not hear is "not installed"
    let Outcome::Skipped(s) = out(&r, "BARE") else {
        panic!("{}", r.line());
    };
    assert!(s.contains("no Tentacle installed"), "{s}");
}

#[test]
fn a_mac_whose_program_is_not_where_it_should_be_needs_a_hand_update() {
    let mut fx = with_mac(|m| {
        *m.now.borrow_mut() = String::new();
        m.hb_tentacle = "0.3.2";
    });
    let (cfg, st, clk) = setup("mac-notfound");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Waiting(w) = out(&r, "MAC") else {
        panic!("{}", r.line());
    };
    assert!(
        w.contains("needs a hand update") && !w.contains("not installed"),
        "{w}"
    );
    assert!(mac_install_cmd(&fx).is_none());
}

#[test]
fn a_release_without_a_verified_mac_build_stops_only_the_macs() {
    let gh = Gh {
        no_mac: true,
        ..Gh::good()
    };
    let mut fx = with_mac(|_| {});
    let (cfg, st, clk) = setup("mac-nobuild");
    let r = run_once(&cfg, &mut fx, &gh, &clk, &st);
    assert_eq!(r.refused, None, "{}", r.line());
    assert_eq!(out(&r, "ARCADE"), Outcome::Updated(OLD.into()));
    let Outcome::Waiting(w) = out(&r, "MAC") else {
        panic!("{}", r.line());
    };
    assert!(w.contains("no verified Mac build"), "{w}");
    assert!(mac_install_cmd(&fx).is_none());
    // the Linux devices got their update, and the run still failed
    assert_eq!(r.exit_code(), 1, "{}", r.line());
    // a Mac build that fails its checks is the same
    let gh = Gh {
        tamper_install: true,
        ..Gh::good()
    };
    let mut fx = with_mac(|_| {});
    let (cfg, st, clk) = setup("mac-badbuild");
    let r = run_once(&cfg, &mut fx, &gh, &clk, &st);
    // the Linux checks refuse the release first: nothing at all is touched
    assert!(r.refused.is_some() && fx.log.is_empty());
}

#[test]
fn a_mac_already_on_the_release_is_current_and_a_dry_run_changes_nothing() {
    let mut fx = with_mac(|m| *m.now.borrow_mut() = "0.3.22".into());
    let (cfg, st, clk) = setup("mac-current");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(out(&r, "MAC"), Outcome::Current, "{}", r.line());
    assert!(mac_install_cmd(&fx).is_none());
    // dry run: says what it would do, writes no ticket, runs no install
    let mut fx = with_mac(|m| m.no_sudo = true);
    // the canary is already current, so the dry run gets as far as the Mac
    *fx.nodes[0].now.borrow_mut() = "0.3.22".into();
    let (mut cfg, st, clk) = setup("mac-dry");
    cfg.dry_run = true;
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "MAC"), Outcome::Waiting(_)));
    assert!(fx.tickets.is_empty() && fx.statuses.is_empty());
    assert!(mac_install_cmd(&fx).is_none());
}

#[test]
fn a_mac_build_that_fails_only_its_own_checks_stops_only_the_macs() {
    for (label, gh) in [
        (
            "mac tarball",
            Gh {
                tamper_mac_tarball: true,
                ..Gh::good()
            },
        ),
        (
            "mac install.sh",
            Gh {
                tamper_mac_install: true,
                ..Gh::good()
            },
        ),
    ] {
        let mut fx = with_mac(|_| {});
        let (cfg, st, clk) = setup(&format!("mac-only-{}", label.replace(' ', "")));
        let r = run_once(&cfg, &mut fx, &gh, &clk, &st);
        assert_eq!(r.refused, None, "{label}: {}", r.line());
        assert_eq!(out(&r, "ARCADE"), Outcome::Updated(OLD.into()), "{label}");
        let Outcome::Waiting(w) = out(&r, "MAC") else {
            panic!("{label}: {}", r.line());
        };
        assert!(w.contains("no verified Mac build"), "{label}: {w}");
        assert!(mac_install_cmd(&fx).is_none(), "{label}");
    }
}

#[test]
fn kora_not_answering_does_not_turn_uninstalled_devices_into_unreachable() {
    // heard long ago is still "had a Tentacle": broken, not "not installed"
    let mut odd = Node::new("DV-4", "ODD", "linux", "aarch64", None);
    odd.hb_tentacle = "0.3.2";
    odd.hb_age_s = 3 * 24 * 3600;
    let mut fx = Fx::new(vec![
        Node::new("DV-1", "ARCADE", "linux", "aarch64", Some(OLD)),
        odd,
    ]);
    let (cfg, st, clk) = setup("hb-old");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "ODD"), Outcome::Waiting(w) if w.starts_with("broken:")),
        "{}",
        r.line()
    );
}

#[test]
fn a_mac_stop_that_never_mends_is_ticketed_once_and_network_drops_never() {
    // 68: a folder that is not root-owned: at once
    let mut fx = with_mac(|m| m.install_exit = 68);
    let (cfg, st, clk) = setup("mac-stuck-68");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "MAC"), Outcome::Waiting(_)),
        "{}",
        r.line()
    );
    assert_eq!(fx.tickets.len(), 1);
    assert!(fx.tickets[0].0.contains("stuck") && fx.tickets[0].0.ends_with("-68"));
    // curl's network codes never make a ticket, however often
    for code in [6, 7, 28, 35, 56] {
        let mut fx = with_mac(|m| m.install_exit = code);
        let (cfg, st, clk) = setup(&format!("mac-net-{code}"));
        for _ in 0..4 {
            let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
            assert!(matches!(out(&r, "MAC"), Outcome::Waiting(_)), "{code}");
        }
        assert!(fx.tickets.is_empty(), "{code}: {:?}", fx.tickets);
    }
    // every stop that may never mend: six runs of each, exactly one ticket at
    // its source (the fake does not drop repeated keys)
    for code in [64, 65, 67, 68, 69, 22, 60] {
        let mut fx = with_mac(|m| m.install_exit = code);
        let (cfg, st, clk) = setup(&format!("mac-once-{code}"));
        for _ in 0..6 {
            run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        }
        assert_eq!(fx.tickets.len(), 1, "{code}: {:?}", fx.tickets);
    }
    // the hand update ticket (no passwordless right): once
    let mut fx = with_mac(|m| m.no_sudo = true);
    let (cfg, st, clk) = setup("mac-once-hand");
    for _ in 0..6 {
        run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    }
    assert_eq!(fx.tickets.len(), 1, "{:?}", fx.tickets);
    // a good install forgets the counts: two curl-22 runs, a good one, then
    // two more still make no ticket
    let (cfg, st, clk) = setup("mac-reset");
    let mut fx = with_mac(|m| m.install_exit = 22);
    for _ in 0..2 {
        run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    }
    for n in fx.nodes.iter_mut().filter(|n| n.kind == "mac") {
        n.install_exit = 0;
    }
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(fx.tickets.is_empty(), "{:?}", fx.tickets);
}

#[test]
fn an_update_that_never_takes_is_not_started_again_at_once() {
    // S3: a wait between starts
    let mut fx = with_ha();
    fx.cut = Some(("ha addons update", false));
    let (cfg, st, clk) = setup("ha-starts-wait");
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(fx.dead);
    fx.dead = false;
    fx.cut = None;
    clk.0.set(clk.0.get() + 30 * 60 * 1000);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Waiting(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("did not take"), "{w}");
    assert_eq!(ha_node(&fx).now.borrow().as_str(), "0.1.7");
    assert!(st.ha_pending("DV-9").is_none());
    // an hour after the first start it goes ahead, with the same backup
    clk.0.set(clk.0.get() + 40 * 60 * 1000);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    assert_eq!(fx.backups.len(), 1);
}

#[test]
fn an_update_that_never_takes_is_given_up_on_after_three_starts() {
    let mut fx = with_ha();
    let (cfg, st, clk) = setup("ha-starts-giveup");
    for i in 0..3 {
        fx.cut = Some(("ha addons update", false));
        later(&clk, 5);
        run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(fx.dead, "start {i}");
        fx.dead = false;
        fx.cut = None;
    }
    assert!(fx.tickets.is_empty());
    later(&clk, 5);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "HA"), Outcome::Unreachable(_)),
        "{}",
        r.line()
    );
    assert_eq!(fx.tickets.len(), 1);
    assert!(st.ha_bad("DV-9", "0.1.8").is_some());
    assert_eq!(ha_node(&fx).now.borrow().as_str(), "0.1.7");
    // and it does not begin again by itself
    later(&clk, 5);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Waiting(_)), "{}", r.line());
    assert_eq!(fx.tickets.len(), 1);
}

// ---------- FT-1367: planned work ----------

#[test]
fn every_update_says_it_is_planned_work_with_an_end_before_it_starts() {
    PLANNED.with(|p| p.borrow_mut().clear());
    let mut nodes = fleet();
    nodes.push(Node::new("DV-14", "FALCON", "nixos", "x86_64", Some(OLD)));
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("planned");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.refused, None, "{}", r.line());
    let said = PLANNED.with(|p| p.borrow().clone());
    for id in ["DV-5", "DV-1", "DV-8", "DV-15"] {
        assert!(
            said.iter().any(|(d, what, _)| d == id && what == "update"),
            "{id}: {said:?}"
        );
    }
    assert!(
        said.iter()
            .any(|(d, what, _)| d == "DV-14" && what == "nixos")
    );
    // never longer than a window may be
    assert!(said.iter().all(|(_, _, m)| *m > 0 && *m <= 30), "{said:?}");
    // said before the first command of the install on that device
    let first = fx
        .log
        .iter()
        .position(|(n, c)| n == "NUC" && c.contains("install.sh"));
    assert!(first.is_some());
}

#[test]
fn a_rollback_says_so_and_a_dry_run_says_nothing() {
    PLANNED.with(|p| p.borrow_mut().clear());
    let mut nodes = fleet();
    nodes[1].broken = true; // ARCADE
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("planned-rollback");
    let _ = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let said = PLANNED.with(|p| p.borrow().clone());
    assert!(
        said.iter()
            .any(|(d, what, _)| d == "DV-1" && what == "rollback"),
        "{said:?}"
    );
    // the rollback script itself leaves the marker on the device
    assert!(fx.touched("ARCADE", "tentacle-planned"));
    assert!(fx.touched("ARCADE", "what=rollback"));
    // a dry run changes and writes nothing, so it says nothing either
    PLANNED.with(|p| p.borrow_mut().clear());
    let mut fx = Fx::new(fleet());
    let (mut cfg, st, clk) = setup("planned-dry");
    cfg.dry_run = true;
    let _ = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(PLANNED.with(|p| p.borrow().is_empty()));
}

// ---- the standing Mac hold (FT-1446) ----

const HOLD_TEXT: &str = "HOLD (FT-1380, 2000-01-01): the first live Mac update waits for a person at a Mac. Not a failure. Delete this file to release.";

fn state_file(tag: &str, name: &str) -> std::path::PathBuf {
    std::env::temp_dir()
        .join(format!("fleet-test-{tag}-{}", std::process::id()))
        .join("state")
        .join(name)
}

fn v(patch: u32) -> flynnos_mcp::fleet::release::Version {
    flynnos_mcp::fleet::release::Version(0, 3, patch)
}

#[test]
fn a_standing_hold_stops_the_macs_on_any_version_until_the_file_is_removed() {
    let mut fx = with_mac(|_| {});
    let (cfg, st, clk) = setup("mac-hold");
    // a hold, and a per-version halt of an older release that means nothing now
    std::fs::write(
        state_file("mac-hold", "hold-mac"),
        "synthetic reason, for a test",
    )
    .unwrap();
    st.halt_mac(v(21), "an old failure").unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Waiting(w) = out(&r, "MAC") else {
        panic!("{}", r.line());
    };
    assert!(
        w.starts_with("Macs held: synthetic reason, for a test"),
        "{w}"
    );
    assert!(
        r.line().contains("Macs held: synthetic reason"),
        "{}",
        r.line()
    );
    assert!(mac_install_cmd(&fx).is_none(), "no Mac was touched");
    assert_eq!(
        out(&r, "ARCADE"),
        Outcome::Updated(OLD.into()),
        "Linux goes on"
    );
    // the hold is not removed by the updater, run after run, newer release or not
    for _ in 0..2 {
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(matches!(out(&r, "MAC"), Outcome::Waiting(w) if w.contains("Macs held")));
        assert!(state_file("mac-hold", "hold-mac").exists());
    }
    assert!(mac_install_cmd(&fx).is_none());
    // removing the file by hand lets the update resume
    std::fs::remove_file(state_file("mac-hold", "hold-mac")).unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(
        out(&r, "MAC"),
        Outcome::Updated(MAC_OLD.into()),
        "{}",
        r.line()
    );
    assert!(!state_file("mac-hold", "hold-mac").exists());
}

#[test]
fn per_version_mac_halts_still_work_as_before() {
    // a halt on an older version does not stop the newer one
    let mut fx = with_mac(|_| {});
    let (cfg, st, clk) = setup("mac-halt-old");
    st.halt_mac(v(21), "a Mac failed on the older release")
        .unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(
        out(&r, "MAC"),
        Outcome::Updated(MAC_OLD.into()),
        "{}",
        r.line()
    );
    // a halt on this version stops the Macs, says so, and is not a standing hold
    let mut fx = with_mac(|_| {});
    let (cfg, st, clk) = setup("mac-halt-this");
    st.halt_mac(v(22), "a Mac failed on this release").unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Waiting(w) = out(&r, "MAC") else {
        panic!("{}", r.line());
    };
    assert!(w.contains("halted") && !w.contains("Macs held"), "{w}");
    assert!(!state_file("mac-halt-this", "hold-mac").exists());
    assert!(mac_install_cmd(&fx).is_none());
}

#[test]
fn the_newest_ft1380_hold_file_becomes_the_standing_hold_once() {
    let mut fx = with_mac(|_| {});
    let (cfg, st, clk) = setup("mac-migrate");
    // older files may be anything; the newest one is the hold
    st.halt_mac(v(21), "a Mac failed").unwrap();
    st.halt_mac(v(30), HOLD_TEXT).unwrap();
    st.halt_mac(v(40), HOLD_TEXT).unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Waiting(w) = out(&r, "MAC") else {
        panic!("{}", r.line());
    };
    assert!(w.starts_with("Macs held: HOLD (FT-1380"), "{w}");
    let made = std::fs::read_to_string(state_file("mac-migrate", "hold-mac")).unwrap();
    assert_eq!(made, HOLD_TEXT);
    assert!(mac_install_cmd(&fx).is_none());
    // removed by hand: it is never made again, and the Macs update
    std::fs::remove_file(state_file("mac-migrate", "hold-mac")).unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(!state_file("mac-migrate", "hold-mac").exists());
    assert_eq!(
        out(&r, "MAC"),
        Outcome::Updated(MAC_OLD.into()),
        "{}",
        r.line()
    );
}

#[test]
fn a_failure_file_is_never_turned_into_a_hold() {
    // the newest file is a failure: an older hold text is not looked at
    let mut fx = with_mac(|_| {});
    let (cfg, st, clk) = setup("mac-migrate-fail");
    st.halt_mac(v(10), HOLD_TEXT).unwrap();
    st.halt_mac(v(21), "MAC: the update failed; restored")
        .unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(!state_file("mac-migrate-fail", "hold-mac").exists());
    assert_eq!(
        out(&r, "MAC"),
        Outcome::Updated(MAC_OLD.into()),
        "{}",
        r.line()
    );
    // a hold file that shows up after the first run is not migrated either
    st.halt_mac(v(50), HOLD_TEXT).unwrap();
    let _ = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(!state_file("mac-migrate-fail", "hold-mac").exists());
}

#[test]
fn the_hold_is_seen_before_it_is_migrated_and_a_dry_run_writes_nothing() {
    let (mut cfg, st, clk) = setup("mac-migrate-dry");
    st.halt_mac(v(40), HOLD_TEXT).unwrap();
    // seen without writing anything (what a dry run does)
    assert!(st.mac_hold().unwrap().starts_with("HOLD (FT-1380"));
    // a dry run changes and writes nothing, the hold file included
    cfg.dry_run = true;
    let mut fx = with_mac(|_| {});
    let _ = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(!state_file("mac-migrate-dry", "hold-mac").exists());
    assert!(!state_file("mac-migrate-dry", "hold-mac-migrated").exists());
    // a real migration writes the file and the marker
    st.migrate_mac_hold();
    assert!(state_file("mac-migrate-dry", "hold-mac").exists());
    assert!(state_file("mac-migrate-dry", "hold-mac-migrated").exists());
}

#[test]
fn a_hold_removed_by_hand_is_not_recreated_even_when_the_marker_was_never_written() {
    // a cut-off first run: hold-mac written, marker not (the old file stays)
    let mut fx = with_mac(|_| {});
    let (cfg, st, clk) = setup("mac-crash");
    st.halt_mac(v(40), HOLD_TEXT).unwrap();
    std::fs::write(state_file("mac-crash", "hold-mac"), HOLD_TEXT).unwrap();
    assert!(!state_file("mac-crash", "hold-mac-migrated").exists());
    // the next run finishes the job: the marker is written, the hold stays
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "MAC"), Outcome::Waiting(w) if w.contains("Macs held")),
        "{}",
        r.line()
    );
    assert!(state_file("mac-crash", "hold-mac-migrated").exists());
    // removed by hand: gone for good
    std::fs::remove_file(state_file("mac-crash", "hold-mac")).unwrap();
    assert!(st.mac_hold().is_none());
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(!state_file("mac-crash", "hold-mac").exists());
    assert_eq!(
        out(&r, "MAC"),
        Outcome::Updated(MAC_OLD.into()),
        "{}",
        r.line()
    );
}

#[test]
fn a_hold_removed_before_any_run_finished_the_marker_is_not_recreated() {
    // hold-mac exists, no marker; migrating writes the marker even so
    let (_cfg, st, _clk) = setup("mac-crash2");
    st.halt_mac(v(40), HOLD_TEXT).unwrap();
    std::fs::write(state_file("mac-crash2", "hold-mac"), HOLD_TEXT).unwrap();
    st.migrate_mac_hold();
    assert!(state_file("mac-crash2", "hold-mac-migrated").exists());
    std::fs::remove_file(state_file("mac-crash2", "hold-mac")).unwrap();
    st.migrate_mac_hold();
    assert!(!state_file("mac-crash2", "hold-mac").exists());
    assert!(st.mac_hold().is_none());
}

#[test]
fn an_unreadable_hold_file_still_holds() {
    for case in ["not-utf8", "folder", "empty"] {
        let tag = format!("mac-hold-odd-{case}");
        let mut fx = with_mac(|_| {});
        let (cfg, st, clk) = setup(&tag);
        let f = state_file(&tag, "hold-mac");
        match case {
            "not-utf8" => std::fs::write(&f, [0xff, 0xfe, 0x80]).unwrap(),
            "folder" => std::fs::create_dir(&f).unwrap(),
            _ => std::fs::write(&f, "").unwrap(),
        }
        assert!(st.mac_hold().is_some(), "{case}");
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(
            matches!(out(&r, "MAC"), Outcome::Waiting(w) if w.contains("Macs held")),
            "{case}: {}",
            r.line()
        );
        assert!(mac_install_cmd(&fx).is_none(), "{case}");
    }
}

// ---------- FT-1435: a window only around work that changes a device ----------

/// The kinds of work said for a device, in order; "over" ends them.
fn said(fx: &Fx, id: &str) -> Vec<String> {
    fx.windows
        .iter()
        .filter(|w| w.0 == id)
        .map(|w| w.1.clone())
        .collect()
}

/// Where in the command log the n-th thing said for a device came.
fn said_at(fx: &Fx, id: &str, n: usize) -> usize {
    fx.windows.iter().filter(|w| w.0 == id).nth(n).unwrap().2
}

fn marker_ended(fx: &Fx, name: &str) -> bool {
    fx.touched(name, "f='/run/tentacle-planned'")
        || fx.touched(name, "f='/var/run/tentacle-planned'")
}

#[test]
fn a_run_where_everything_is_current_or_off_writes_no_window() {
    let mut nodes = fleet();
    nodes[2].off = true; // the PiKVM
    nodes.push(Node::new("DV-14", "FALCON", "nixos", "x86_64", Some(OLD)));
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("windows-current");
    let _ = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    fx.windows.clear();
    fx.log.clear();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.updated(), 0, "{}", r.line());
    assert!(fx.windows.is_empty(), "{:?}", fx.windows);
    assert!(
        fx.log.iter().all(|(_, c)| !c.contains("tentacle-planned")),
        "no marker is touched either"
    );
}

#[test]
fn an_ha_app_with_nothing_to_update_writes_no_window() {
    let mut fx = ha_no_app_update("0.3.22");
    let (cfg, st, clk) = setup("windows-ha-current");
    let mut gh = Gh::good();
    gh.app_ver = "0.1.7";
    let r = run_once(&cfg, &mut fx, &gh, &clk, &st);
    assert_eq!(out(&r, "HA"), Outcome::Current, "{}", r.line());
    assert!(said(&fx, "DV-9").is_empty(), "{:?}", fx.windows);
}

#[test]
fn a_real_update_opens_its_window_just_before_the_change_and_ends_it_after() {
    let mut nodes = fleet();
    nodes.push(Node::new("DV-14", "FALCON", "nixos", "x86_64", Some(OLD)));
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("windows-update");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.updated(), 5, "{}", r.line());
    for (id, what, change) in [
        ("DV-1", "update", "sha256sum -c --strict"),
        ("DV-5", "update", "sha256sum -c --strict"),
        ("DV-14", "nixos", "nixos-rebuild switch --flake"),
    ] {
        assert_eq!(said(&fx, id), [what, "over"], "{id}");
        let at = said_at(&fx, id, 0);
        assert!(fx.log[at].1.contains(change), "{id}: {}", fx.log[at].1);
        assert!(said_at(&fx, id, 1) > at);
    }
    for name in ["ARCADE", "NUC", "FALCON"] {
        assert!(marker_ended(&fx, name), "{name}");
    }
}

#[test]
fn a_failed_update_and_its_rollback_still_end_the_window() {
    let mut nodes = fleet();
    nodes[1].broken = true; // ARCADE
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("windows-failed");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "ARCADE"), Outcome::Failed(_)),
        "{}",
        r.line()
    );
    assert_eq!(said(&fx, "DV-1"), ["update", "rollback", "over"]);
    assert!(marker_ended(&fx, "ARCADE"));
    // the devices that were not tried have none
    for id in ["DV-5", "DV-8", "DV-15"] {
        assert!(said(&fx, id).is_empty(), "{id}");
    }
}

#[test]
fn an_ha_app_update_has_a_window_and_ends_it() {
    let mut fx = with_ha();
    let (cfg, st, clk) = setup("windows-ha");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(
        out(&r, "HA"),
        Outcome::Updated("0.1.7".into()),
        "{}",
        r.line()
    );
    assert_eq!(said(&fx, "DV-9"), ["ha_app", "over"]);
    let at = said_at(&fx, "DV-9", 0);
    let ha: Vec<_> = fx.log.iter().skip(at).filter(|(n, _)| n == "HA").collect();
    assert!(ha[0].1.starts_with("ha addons update"), "{}", ha[0].1);
}

#[test]
fn a_mac_update_has_a_window_and_a_held_mac_has_none() {
    let mut fx = with_mac(|_| {});
    let (cfg, st, clk) = setup("windows-mac");
    let _ = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    // said again after the install, so that the checks are inside it
    assert_eq!(said(&fx, "DV-7"), ["macos", "macos", "over"]);
    assert!(fx.touched("MAC", "f='/var/run/tentacle-planned'"));

    let mut fx = with_mac(|_| {});
    let (cfg, st, clk) = setup("windows-mac-held");
    std::fs::write(state_file("windows-mac-held", "hold-mac"), "synthetic").unwrap();
    let _ = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(said(&fx, "DV-7").is_empty(), "{:?}", fx.windows);
    assert!(!fx.touched("MAC", "tentacle-planned"));
}

// ---------- FT-1380: a hold on one Mac ----------

fn two_macs() -> Fx {
    Fx::new(vec![
        Node::new("DV-1", "ARCADE", "linux", "aarch64", Some(OLD)),
        Node::new("DV-7", "MAC", "mac", "arm64", Some(MAC_OLD)),
        Node::new("DV-9", "MAC2", "mac", "arm64", Some(MAC_OLD)),
    ])
}

#[test]
fn a_hold_on_one_mac_holds_that_mac_only() {
    let mut fx = two_macs();
    let (cfg, st, clk) = setup("hold-one");
    std::fs::write(
        state_file("hold-one", "hold-mac-DV-9"),
        "synthetic reason, for a test",
    )
    .unwrap();
    // a failure halt of an older release is a different thing
    st.halt_mac(v(21), "an old failure").unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(
        out(&r, "MAC"),
        Outcome::Updated(MAC_OLD.into()),
        "{}",
        r.line()
    );
    assert_eq!(
        out(&r, "MAC2"),
        Outcome::Waiting("held (hold-mac-DV-9): synthetic reason, for a test".into())
    );
    assert!(
        r.line()
            .contains("MAC2: held (hold-mac-DV-9): synthetic reason"),
        "{}",
        r.line()
    );
    assert!(!fx.touched("MAC2", "shasum -a 256 -c --strict"));
    assert!(said(&fx, "DV-9").is_empty());
    // the updater never removes it
    assert!(state_file("hold-one", "hold-mac-DV-9").exists());
    // and it is not the hold on all Macs
    assert!(st.mac_hold().is_none());
}

#[test]
fn an_unreadable_hold_on_one_mac_still_holds_it() {
    for case in ["not-utf8", "folder", "empty", "dangling link"] {
        let tag = format!("hold-one-odd-{}", case.replace(' ', "-"));
        let mut fx = two_macs();
        let (cfg, st, clk) = setup(&tag);
        let f = state_file(&tag, "hold-mac-DV-9");
        match case {
            "not-utf8" => std::fs::write(&f, [0xff, 0xfe, 0x80]).unwrap(),
            "folder" => std::fs::create_dir(&f).unwrap(),
            "empty" => std::fs::write(&f, "").unwrap(),
            _ => std::os::unix::fs::symlink("/nonexistent/synthetic", &f).unwrap(),
        }
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(
            matches!(out(&r, "MAC2"), Outcome::Waiting(w) if w.starts_with("held (hold-mac-DV-9)")),
            "{case}: {}",
            r.line()
        );
        assert!(!fx.touched("MAC2", "shasum -a 256 -c --strict"), "{case}");
        assert_eq!(out(&r, "MAC"), Outcome::Updated(MAC_OLD.into()), "{case}");
    }
}

#[test]
fn the_hold_on_all_macs_still_holds_all_and_narrows_to_one() {
    let mut fx = two_macs();
    let (cfg, st, clk) = setup("hold-narrow");
    std::fs::write(state_file("hold-narrow", "hold-mac"), "synthetic, all").unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    for name in ["MAC", "MAC2"] {
        assert!(
            matches!(out(&r, name), Outcome::Waiting(w) if w.starts_with("Macs held")),
            "{}",
            r.line()
        );
    }
    // the safe order: the one hold first, then the hold on all goes
    std::fs::write(state_file("hold-narrow", "hold-mac-DV-9"), "synthetic, one").unwrap();
    std::fs::remove_file(state_file("hold-narrow", "hold-mac")).unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(
        out(&r, "MAC"),
        Outcome::Updated(MAC_OLD.into()),
        "{}",
        r.line()
    );
    assert!(
        matches!(out(&r, "MAC2"), Outcome::Waiting(w) if w.contains("synthetic, one")),
        "{}",
        r.line()
    );
    assert!(!state_file("hold-narrow", "hold-mac").exists());
}

#[test]
fn only_a_device_id_names_a_hold_file() {
    let (_cfg, st, _clk) = setup("hold-names");
    std::fs::write(state_file("hold-names", "hold-mac-migrated"), "done").unwrap();
    assert!(st.mac_device_hold("DV-9").is_none());
    for bad in ["migrated", "../x", "", "DV-09"] {
        assert!(
            st.mac_device_hold(bad).is_some(),
            "{bad}: held, not guessed"
        );
    }
}

// ---------- FT-1435: the windows the updater leaves for Kora ----------

#[test]
fn a_window_the_updater_opened_ends_soon_after_the_work() {
    use flynnos_mcp::fleet::real::PlannedFiles;
    use kora_core::planned::Window;
    let d = std::env::temp_dir().join(format!("fleet-test-planned-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let read = |name: &str| Window::parse(&std::fs::read_to_string(d.join(name)).unwrap()).unwrap();
    let t0 = 1_800_000_000_000;
    let mut p = PlannedFiles::new(d.clone());
    p.open("DV-5", "update", &["tentacle.service"], t0, 25);
    p.open("DV-5", "rollback", &["tentacle.service"], t0 + 60_000, 25);
    p.open("DV-7", "macos", &["tentacle.service"], t0, 25);
    p.over("DV-5", t0 + 120_000, 180);
    for name in ["DV-5-update.window", "DV-5-rollback.window"] {
        assert_eq!(read(name).end_ms, t0 + 300_000, "{name}");
        assert!(read(name).check().is_ok());
    }
    assert_eq!(read("DV-7-macos.window").end_ms, t0 + 25 * 60_000, "other");
    // a device nothing was opened on: nothing is made
    p.over("DV-13", t0, 180);
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 3);
    // a window is never made longer by ending it
    p.over("DV-7", t0 + 24 * 60_000, 180);
    assert_eq!(read("DV-7-macos.window").end_ms, t0 + 25 * 60_000);
    let _ = std::fs::remove_dir_all(&d);
}

// ---------- FT-1435: an unknown result leaves the window to expire ----------

#[test]
fn a_device_that_goes_off_mid_install_keeps_its_window_and_the_recovery_ends_its_own() {
    let mut nodes = fleet();
    nodes[1].drop_on_install = true; // ARCADE
    nodes[1].broken = true;
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("windows-off");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "ARCADE"), Outcome::Waiting(_)));
    // the install may still be running: no end, neither file nor marker
    assert_eq!(said(&fx, "DV-1"), ["update"]);
    assert!(!marker_ended(&fx, "ARCADE"));
    // back at the next contact: the recovery puts the old one back, with a
    // window of its own that it does end
    fx.nodes[1].off = false;
    fx.nodes[1].drop_on_install = false;
    fx.windows.clear();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "ARCADE"), Outcome::Failed(_)),
        "{}",
        r.line()
    );
    assert_eq!(said(&fx, "DV-1"), ["rollback", "over"]);
    assert!(marker_ended(&fx, "ARCADE"));
}

#[test]
fn an_app_update_with_an_unknown_result_keeps_its_window() {
    let mut fx = with_ha();
    fx.nodes[1].drop_after_update = true;
    let (cfg, st, clk) = setup("windows-ha-drop");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Unreachable(_)));
    assert_eq!(said(&fx, "DV-9"), ["ha_app"]);
}

#[test]
fn settling_an_app_update_during_a_halt_ends_the_window_of_its_restore() {
    let mut fx = with_ha();
    fx.nodes[1].new_unhealthy = true;
    let (cfg, st, clk) = cut_after_update(&mut fx, "windows-ha-settle");
    st.halt(v(22), "NUC failed; the rollout is halted").unwrap();
    later(&clk, 3);
    fx.windows.clear();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Failed(_)), "{}", r.line());
    assert_eq!(said(&fx, "DV-9"), ["rollback", "over"]);
}

#[test]
fn a_nixos_rollback_ends_the_window_only_when_its_result_is_known() {
    for lost in [false, true] {
        let mut falcon = Node::new("DV-9", "Falcon", "nixos", "x86_64", Some(OLD));
        falcon.broken = true;
        let mut fx = Fx::new(vec![
            Node::new("DV-1", "ARCADE", "linux", "aarch64", Some(OLD)),
            falcon,
        ]);
        if lost {
            // the connection goes away as the rollback starts
            fx.cut = Some(("--switch-generation", false));
        }
        let (cfg, st, clk) = setup(&format!("windows-nix-rollback-{lost}"));
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(
            matches!(out(&r, "Falcon"), Outcome::Failed(_)),
            "{}",
            r.line()
        );
        let want: &[&str] = if lost {
            &["nixos", "rollback"]
        } else {
            &["nixos", "rollback", "over"]
        };
        assert_eq!(said(&fx, "DV-9"), want, "{lost}");
    }
}

// ---------- FT-1380: the two holds together ----------

#[test]
fn a_hold_on_one_mac_still_lets_a_begun_install_be_settled() {
    let mut fx = two_macs();
    fx.nodes[2].drop_on_install = true; // MAC2, DV-9
    let (cfg, st, clk) = setup("hold-pending");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "MAC2"), Outcome::Waiting(_)),
        "{}",
        r.line()
    );
    assert!(st.pending("DV-9").is_some());
    // held before it is back: the half-done install is still looked at, and
    // no new one is started
    std::fs::write(state_file("hold-pending", "hold-mac-DV-9"), "synthetic").unwrap();
    fx.nodes[2].off = false;
    fx.nodes[2].drop_on_install = false;
    fx.log.clear();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    // settled (it is healthy on the new version), then held like any other run
    assert!(st.pending("DV-9").is_none(), "{}", r.line());
    assert!(!fx.cmds("MAC2").is_empty(), "it was looked at");
    assert!(
        matches!(out(&r, "MAC2"), Outcome::Waiting(w) if w.starts_with("held (hold-mac-DV-9)")),
        "{}",
        r.line()
    );
    assert!(!fx.touched("MAC2", "shasum -a 256 -c --strict"));
}

#[test]
fn the_hold_on_all_macs_is_read_first_and_a_pipe_there_does_not_hang() {
    let mut fx = two_macs();
    let (cfg, st, clk) = setup("hold-both");
    let all = state_file("hold-both", "hold-mac");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&all)
            .status()
            .unwrap()
            .success()
    );
    std::fs::write(state_file("hold-both", "hold-mac-DV-9"), "synthetic").unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    for name in ["MAC", "MAC2"] {
        assert!(
            matches!(out(&r, name), Outcome::Waiting(w) if w.starts_with("Macs held")),
            "{}",
            r.line()
        );
    }
}

// ---------- FT-1356: the exit status Kora reads ----------

#[test]
fn only_files_that_do_not_check_out_end_a_run_with_their_own_status() {
    let good = Gh::good;
    for (label, gh, want) in [
        ("fine", good(), 0),
        (
            "not on main",
            Gh {
                on_main: false,
                ..good()
            },
            3,
        ),
        (
            "checksum",
            Gh {
                tamper_tarball: true,
                ..good()
            },
            3,
        ),
        (
            "install.sh",
            Gh {
                tamper_install: true,
                ..good()
            },
            3,
        ),
        (
            "tag moved",
            Gh {
                moves: true,
                ..good()
            },
            3,
        ),
        (
            "mac checksum",
            Gh {
                tamper_mac_tarball: true,
                ..good()
            },
            3,
        ),
        (
            "mac install.sh",
            Gh {
                tamper_mac_install: true,
                ..good()
            },
            3,
        ),
        (
            "no attestation",
            Gh {
                attest_ok: false,
                ..good()
            },
            1,
        ),
        (
            "GitHub down",
            Gh {
                down: true,
                ..good()
            },
            1,
        ),
    ] {
        let mut fx = Fx::new(fleet());
        let (cfg, st, clk) = setup(&format!("exit-{}", label.replace(' ', "-")));
        let r = run_once(&cfg, &mut fx, &gh, &clk, &st);
        assert_eq!(r.exit_code(), want, "{label}: {}", r.line());
    }
}

// ---------- a Mac build that cannot be verified is a failed run ----------

#[test]
fn a_mac_attestation_refused_fails_the_run_but_not_the_linux_updates() {
    let gh = Gh {
        attest_mac: false,
        ..Gh::good()
    };
    let mut fx = with_mac(|_| {});
    let (cfg, st, clk) = setup("mac-no-attestation");
    let r = run_once(&cfg, &mut fx, &gh, &clk, &st);
    assert_eq!(r.refused, None, "{}", r.line());
    assert_eq!(out(&r, "ARCADE"), Outcome::Updated(OLD.into()));
    assert!(mac_install_cmd(&fx).is_none());
    assert_eq!(r.exit_code(), 1, "{}", r.line());
    assert!(r.line().contains("no verified Mac build: attestation of"));
}

#[test]
fn a_mac_download_failed_fails_the_run_even_with_every_mac_held() {
    let gh = Gh {
        mac_download_fails: true,
        ..Gh::good()
    };
    let mut fx = with_mac(|_| {});
    let (cfg, st, clk) = setup("mac-no-download");
    std::fs::write(state_file("mac-no-download", "hold-mac"), "synthetic").unwrap();
    let r = run_once(&cfg, &mut fx, &gh, &clk, &st);
    assert_eq!(out(&r, "ARCADE"), Outcome::Updated(OLD.into()));
    assert_eq!(r.exit_code(), 1, "{}", r.line());
    assert!(r.line().contains("no verified Mac build: download of"));
}

#[test]
fn a_held_mac_with_a_good_build_is_a_good_run() {
    let mut fx = with_mac(|_| {});
    let (cfg, st, clk) = setup("mac-held-good");
    std::fs::write(state_file("mac-held-good", "hold-mac"), "synthetic").unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "MAC"), Outcome::Waiting(_)),
        "{}",
        r.line()
    );
    assert_eq!(r.exit_code(), 0, "{}", r.line());
}

#[test]
fn a_hold_file_that_cannot_be_looked_for_holds_the_macs() {
    let (_cfg, st, _clk) = setup("hold-unknown");
    assert!(st.mac_hold().is_none());
    // the state folder is now a file: asking for `hold-mac` under it fails
    // with something other than "not found"
    let dir = state_file("hold-unknown", "hold-mac")
        .parent()
        .unwrap()
        .to_owned();
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::write(&dir, "synthetic").unwrap();
    assert_eq!(st.mac_hold().as_deref(), Some("standing hold (hold-mac)"));
    assert!(st.mac_device_hold("DV-9").is_some());
}

// ---------- FT-1596: a lost poll is not a failed install ----------

fn nothing_halted(st: &State) {
    assert!(st.halted(v(22)).is_none(), "no halt file");
}

#[test]
fn an_install_whose_result_was_lost_is_judged_by_the_device() {
    let mut nodes = fleet();
    nodes[1].lose_poll = true; // ARCADE
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("lost-poll");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(
        out(&r, "ARCADE"),
        Outcome::Updated(OLD.into()),
        "{}",
        r.line()
    );
    assert!(!rolled_back(&fx, "ARCADE"));
    assert!(!r.halted && fx.tickets.is_empty());
    nothing_halted(&st);
    assert!(st.pending("DV-1").is_none());
    assert!(matches!(out(&r, "NUC"), Outcome::Updated(_)));
}

#[test]
fn an_install_still_running_after_a_lost_connection_is_left_to_finish() {
    let mut nodes = fleet();
    nodes[1].lose_poll = true;
    nodes[1].install_busy = true;
    nodes[1].broken = true; // nothing is judged while it runs
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("still-running");
    for _ in 0..2 {
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(!r.halted, "{}", r.line());
        assert!(!rolled_back(&fx, "ARCADE"));
        assert!(st.pending("DV-1").is_some(), "the record is kept");
    }
    nothing_halted(&st);
    fx.nodes[1].install_busy = false;
    fx.nodes[1].broken = false;
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(out(&r, "ARCADE"), Outcome::Current, "{}", r.line());
    assert!(st.pending("DV-1").is_none());
}

#[test]
fn a_lost_connection_that_changed_nothing_is_waiting() {
    let mut nodes = fleet();
    nodes[1].break_conn = true;
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("lost-nothing");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "ARCADE"), Outcome::Waiting(w) if w.contains("nothing was changed")),
        "{}",
        r.line()
    );
    assert!(!rolled_back(&fx, "ARCADE") && !r.halted);
    assert!(st.pending("DV-1").is_none());
}

// ---------- FT-1597: NixOS goes back only to the generation it left ----------

fn nix_fleet(f: impl FnOnce(&mut Node)) -> Fx {
    let mut falcon = Node::new("DV-14", "Falcon", "nixos", "x86_64", Some(OLD));
    f(&mut falcon);
    Fx::new(vec![
        Node::new("DV-1", "ARCADE", "linux", "aarch64", Some(OLD)),
        falcon,
    ])
}

#[test]
fn a_switch_that_made_no_generation_rolls_nothing_back() {
    let mut fx = nix_fleet(|n| n.switch_lost = Some(false));
    let (cfg, st, clk) = setup("nix-nogen");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "Falcon"), Outcome::Waiting(w) if w.contains("nothing was changed")),
        "{}",
        r.line()
    );
    assert!(!r.halted && st.pending("DV-14").is_none());
    assert!(!fx.touched("Falcon", "--switch-generation"));
    assert!(!fx.touched("Falcon", "--rollback"));
    assert!(fx.touched("Falcon", "checkout -- tentacle-pin.json"));
}

#[test]
fn a_switch_whose_result_was_lost_but_is_healthy_is_updated() {
    let mut fx = nix_fleet(|n| n.switch_lost = Some(true));
    let (cfg, st, clk) = setup("nix-lost-ok");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(
        out(&r, "Falcon"),
        Outcome::Updated(OLD.into()),
        "{}",
        r.line()
    );
    assert!(!fx.touched("Falcon", "--switch-generation"));
    assert!(fx.touched("Falcon", "commit -q"));
}

// ---------- FT-1599: a removed device blocks nobody ----------

#[test]
fn a_device_removed_mid_install_is_parked_with_one_ticket() {
    let mut fx = Fx::new(fleet());
    let (cfg, st, clk) = setup("removed");
    st.set_pending(
        "DV-99",
        &flynnos_mcp::fleet::state::Pending {
            target: v(22),
            prev: v(21),
            pikvm: false,
            mac: false,
            generation: None,
            made: None,
        },
    )
    .unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.refused, None, "{}", r.line());
    for n in ["ARCADE", "NUC", "KVM", "SAW"] {
        assert!(matches!(out(&r, n), Outcome::Updated(_)), "{n}");
    }
    assert_eq!(fx.tickets.len(), 1);
    assert!(fx.tickets[0].1.contains("DV-99"));
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.refused, None, "{}", r.line());
    assert_eq!(fx.tickets.len(), 1, "one ticket only");
    assert_eq!(st.parked_devices(), ["DV-99"]);
    // listed again: it is checked like any half-done install
    fx.nodes
        .push(Node::new("DV-99", "BACK", "linux", "x86_64", Some(OLD)));
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.refused, None, "{}", r.line());
    assert!(fx.touched("BACK", "echo \"active="));
    assert!(st.parked_devices().is_empty() && st.pending("DV-99").is_none());
}

// ---------- FT-1600 and FT-1601 ----------

#[test]
fn a_cut_backup_list_is_an_error_not_a_missing_backup() {
    let mut fx = with_ha();
    fx.nodes[1].cut_list = true;
    let (cfg, st, clk) = setup("cut-list");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "HA"), Outcome::Unreachable(w) if w.contains("cut short")),
        "{}",
        r.line()
    );
    assert!(!fx.touched("HA", "ha backups new"));
    assert!(!fx.touched("HA", "ha addons update"));
}

#[test]
fn the_options_are_never_part_of_a_command() {
    let mut fx = with_ha();
    let (cfg, st, clk) = setup("options-stay");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    let post: Vec<&str> = fx
        .cmds("HA")
        .into_iter()
        .filter(|c| c.contains("/options"))
        .collect();
    assert_eq!(post.len(), 1);
    assert!(post[0].contains("--data-binary @-") && !post[0].contains("<<"));
}

// ---------- FT-1604: a failed download halts nothing ----------

#[test]
fn a_download_that_fails_on_one_device_waits_and_halts_nothing() {
    let mut nodes = fleet();
    nodes[0].install_exit = 75; // NUC
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("download");
    for run in 1..=4 {
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(
            matches!(out(&r, "NUC"), Outcome::Waiting(_)),
            "{}",
            r.line()
        );
        assert!(!r.halted && r.failed() == 0);
        assert!(matches!(
            out(&r, "KVM"),
            Outcome::Updated(_) | Outcome::Current
        ));
        assert_eq!(fx.tickets.len(), usize::from(run >= 3), "run {run}");
    }
    nothing_halted(&st);
    assert!(!rolled_back(&fx, "NUC"));
    assert!(st.pending("DV-5").is_none());
}

#[test]
fn a_hash_mismatch_on_one_device_still_halts() {
    let mut nodes = fleet();
    nodes[0].install_exit = 3;
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("hash");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "NUC"), Outcome::Failed(_)), "{}", r.line());
    assert!(r.halted && st.halted(v(22)).is_some());
}

// ---------- FT-1612: an idle run sends nothing ----------

#[test]
fn devices_kora_hears_on_the_release_are_not_contacted() {
    let nodes = fleet();
    for n in &nodes {
        n.now.replace("0.3.22".into());
    }
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("idle");
    // the first run looks once, to learn what each device is
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    fx.log.clear();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.done(), 4, "{}", r.line());
    assert!(fx.log.is_empty(), "{:?}", fx.log);
    // a stale heartbeat, or another version, leads to a real look: one probe
    fx.nodes[0].hb_age_s = 3600;
    fx.nodes[2].hb_tentacle = "0.3.21";
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(fx.cmds("NUC").len(), 1, "{}", r.line());
    assert_eq!(fx.cmds("KVM").len(), 1);
    assert!(fx.cmds("ARCADE").is_empty() && fx.cmds("SAW").is_empty());
    assert!(matches!(out(&r, "NUC"), Outcome::Unreachable(_)));
}

// ---------- FT-1581: behind devices are seen ----------

#[test]
fn a_device_behind_for_days_is_listed_and_ticketed_once() {
    let mut nodes = fleet();
    nodes[2].off = true; // KVM
    nodes[2].hb_age_s = 100_000;
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("behind");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.behind.len(), 1, "{}", r.line());
    assert_eq!((r.behind[0].days, r.behind[0].state), (0, "off"));
    assert!(fx.tickets.is_empty());
    later(&clk, 8 * 24);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        r.line().contains("behind: KVM on 0.3.21 for 8d (off)"),
        "{}",
        r.line()
    );
    assert_eq!(fx.tickets.len(), 1);
    assert!(fx.tickets[0].1.contains("off or away"));
    later(&clk, 30 * 24);
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(fx.tickets.len(), 1, "once per release line");
    // back and updated: no longer behind
    fx.nodes[2].off = false;
    fx.nodes[2].hb_age_s = 0;
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(r.behind.is_empty(), "{}", r.line());
}

#[test]
fn a_held_mac_is_listed_behind_without_a_ticket() {
    let mut fx = with_mac(|_| {});
    let (cfg, st, clk) = setup("behind-held");
    std::fs::write(state_file("behind-held", "hold-mac-DV-7"), "synthetic").unwrap();
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    later(&clk, 30 * 24);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(r.behind[0].state, "held", "{}", r.line());
    assert!(fx.tickets.is_empty());
}

#[test]
fn a_device_that_had_a_version_and_now_has_none_is_broken() {
    let mut fx = Fx::new(fleet());
    let (cfg, st, clk) = setup("broken-binary");
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    fx.nodes[0].now.replace(String::new());
    fx.nodes[0].hb_age_s = 100_000;
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "NUC"), Outcome::Waiting(w) if w.starts_with("broken:")),
        "{}",
        r.line()
    );
    assert_eq!(r.behind[0].state, "broken");
}

// ---------- review of #983 ----------

#[test]
fn a_switch_still_running_waits_and_is_settled_later() {
    let mut fx = nix_fleet(|n| {
        n.switch_lost = Some(true);
        n.install_busy = true;
    });
    let (cfg, st, clk) = setup("nix-busy");
    for _ in 0..2 {
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(
            matches!(out(&r, "Falcon"), Outcome::Waiting(w) if w.contains("still running")),
            "{}",
            r.line()
        );
        assert!(!r.halted && r.refused.is_none() && fx.tickets.is_empty());
        assert!(!fx.touched("Falcon", "--switch-generation"));
        assert_eq!(st.pending("DV-14").and_then(|p| p.generation), Some(41));
    }
    nothing_halted(&st);
    fx.nodes[1].install_busy = false;
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(
        out(&r, "Falcon"),
        Outcome::Updated(OLD.into()),
        "{}",
        r.line()
    );
    assert!(fx.touched("Falcon", "commit -q"));
    assert!(st.pending("DV-14").is_none());
}

#[test]
fn a_laptop_that_sleeps_during_the_switch_halts_nothing_and_holds_nobody() {
    let mut falcon = Node::new("DV-14", "Falcon", "nixos", "x86_64", Some(OLD));
    falcon.switch_sleeps = true;
    let mut fx = Fx::new(vec![
        Node::new("DV-1", "ARCADE", "linux", "aarch64", Some(OLD)),
        falcon,
        Node::new("DV-15", "SAW", "linux", "aarch64", Some(OLD)),
    ]);
    let (cfg, st, clk) = setup("nix-sleep");
    for _ in 0..2 {
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(
            matches!(out(&r, "Falcon"), Outcome::Waiting(_)),
            "{}",
            r.line()
        );
        assert!(
            matches!(out(&r, "SAW"), Outcome::Updated(_) | Outcome::Current),
            "{}",
            r.line()
        );
        assert!(!r.halted && r.refused.is_none() && fx.tickets.is_empty());
    }
    nothing_halted(&st);
    // it wakes and the new release is not healthy: back to exactly 41
    fx.nodes[1].asleep.replace(false);
    fx.nodes[1].broken = true;
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        fx.touched("Falcon", "--switch-generation 41 "),
        "{}",
        r.line()
    );
    assert!(st.halted(v(22)).is_some() && st.pending("DV-14").is_none());
}

#[test]
fn kora_unreadable_after_an_install_puts_nothing_back() {
    for (tag, kind, name, id) in [
        ("blind-linux", "linux", "NUC", "DV-5"),
        ("blind-nix", "nixos", "Falcon", "DV-14"),
        ("blind-mac", "mac", "MAC", "DV-7"),
    ] {
        let old = if kind == "mac" { MAC_OLD } else { OLD };
        let arch = if kind == "mac" { "arm64" } else { "x86_64" };
        let mut node = Node::new(id, name, kind, arch, Some(old));
        node.kora_down_on_new = true;
        let mut fx = Fx::new(vec![
            Node::new("DV-1", "ARCADE", "linux", "aarch64", Some(OLD)),
            node,
        ]);
        let (cfg, st, clk) = setup(tag);
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(
            matches!(out(&r, name), Outcome::Waiting(w) if w.contains("not known")),
            "{tag}: {}",
            r.line()
        );
        assert!(!r.halted && fx.tickets.is_empty(), "{tag}");
        assert!(!fx.touched(name, "--switch-generation"), "{tag}");
        assert!(!rolled_back(&fx, name), "{tag}");
        assert!(st.pending(id).is_some(), "{tag}: the record is kept");
        fx.nodes[1].kora_down_on_new = false;
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(
            matches!(out(&r, name), Outcome::Current | Outcome::Updated(_)),
            "{tag}: {}",
            r.line()
        );
        assert!(st.pending(id).is_none(), "{tag}");
    }
}

#[test]
fn a_ticket_that_could_not_be_filed_is_filed_later_and_once() {
    let mut nodes = fleet();
    nodes[0].install_exit = 75; // NUC
    let mut fx = Fx::new(nodes);
    fx.file_fails = 1;
    let (cfg, st, clk) = setup("ticket-later");
    for (run, filed) in [(1, 0), (2, 0), (3, 0), (4, 1), (5, 1)] {
        run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert_eq!(fx.tickets.len(), filed, "run {run}");
    }
}

#[test]
fn a_later_problem_in_the_same_release_line_gets_its_own_ticket() {
    let mut fx = Fx::new(fleet());
    let (cfg, st, clk) = setup("second-episode");
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let break_it = |fx: &mut Fx| {
        fx.nodes[0].now.replace(String::new());
        fx.nodes[0].hb_age_s = 100_000;
    };
    for episode in 1..=2 {
        break_it(&mut fx);
        run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        later(&clk, 8 * 24);
        run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert_eq!(distinct_ticket_keys(&fx), episode, "{:?}", fx.tickets);
        fx.nodes[0].now.replace("0.3.22".into());
        fx.nodes[0].hb_age_s = 0;
        later(&clk, 25);
        run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    }
}

#[test]
fn a_device_that_is_often_off_gets_one_ticket_per_release_line() {
    let mut fx = Fx::new(fleet());
    let (cfg, st, clk) = setup("often-off");
    for _ in 0..2 {
        fx.nodes[2].off = true;
        fx.nodes[2].hb_age_s = 100_000;
        fx.nodes[2].now.replace(OLD.into());
        run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        later(&clk, 8 * 24);
        run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        fx.nodes[2].off = false;
        fx.nodes[2].hb_age_s = 0;
        run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    }
    assert_eq!(fx.tickets.len(), 1, "{:?}", fx.tickets);
}

#[test]
fn a_halted_run_still_says_who_is_behind() {
    let mut fx = Fx::new(fleet());
    let (cfg, st, clk) = setup("halted-behind");
    st.halt(v(22), "synthetic").unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(r.refused.is_some() && r.behind.len() == 4, "{:?}", r.behind);
    assert_eq!(fx.statuses.len(), 1);
    assert!(fx.log.is_empty(), "no device was contacted");
    later(&clk, 8 * 24);
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(fx.tickets.len(), 4);
}

#[test]
fn a_taken_lock_is_busy_and_a_full_disk_is_that_devices_fault() {
    let mut nodes = fleet();
    nodes[0].install_exit = 77; // NUC
    nodes[3].install_exit = 76; // SAW
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("busy-disk");
    for _ in 0..2 {
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(
            matches!(out(&r, "NUC"), Outcome::Waiting(w) if w.starts_with("busy:")),
            "{}",
            r.line()
        );
        assert!(
            matches!(out(&r, "SAW"), Outcome::Waiting(_)),
            "{}",
            r.line()
        );
        assert!(!r.halted && r.failed() == 0);
        assert!(matches!(
            out(&r, "KVM"),
            Outcome::Updated(_) | Outcome::Current
        ));
    }
    assert_eq!(fx.tickets.len(), 1);
    assert!(fx.tickets[0].1.contains("disk is probably full"));
    nothing_halted(&st);
    assert!(st.pending("DV-5").is_none() && st.pending("DV-15").is_none());
}

#[test]
fn a_build_error_after_a_retry_warning_fails_at_once() {
    let mut fx = nix_fleet(|n| {
        n.build_fails = true;
        n.build_stderr = "warning: unable to download 'x': Could not resolve host; retrying\nerror: builder for 'y.drv' failed with exit code 1";
    });
    let (cfg, st, clk) = setup("nix-retry-warning");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "Falcon"), Outcome::Failed(_)),
        "{}",
        r.line()
    );
    assert!(st.halted(v(22)).is_some());
}

#[test]
fn an_app_behind_its_pair_is_not_current() {
    // the store offers nothing, but the release pairs with a newer app
    let mut fx = with_ha();
    fx.nodes[1].ha_latest = "0.1.7";
    fx.nodes[1].hb_tentacle = "0.3.22";
    let (cfg, st, clk) = setup("app-behind");
    for _ in 0..2 {
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(
            matches!(out(&r, "HA"), Outcome::Waiting(w) if w.starts_with("the app is at 0.1.7")),
            "{}",
            r.line()
        );
    }
}

#[test]
fn the_heartbeat_shortcut_for_the_app_lasts_a_day() {
    let mut fx = with_ha();
    let (cfg, st, clk) = setup("app-shortcut");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    // the app's Tentacle is heard on the release
    fx.nodes[1].hb_tentacle = "0.3.22";
    fx.log.clear();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(out(&r, "HA"), Outcome::Current, "{}", r.line());
    assert!(fx.cmds("HA").is_empty());
    later(&clk, 25);
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        !fx.cmds("HA").is_empty(),
        "a day later it is looked at again"
    );
}

// ---------- second review of #983 ----------

/// An open NixOS record for `target`: switched from generation 41.
fn open_switch(st: &State, target: u32, made: Option<u64>) {
    st.set_pending(
        "DV-14",
        &flynnos_mcp::fleet::state::Pending {
            target: v(target),
            prev: v(20),
            pikvm: false,
            mac: false,
            generation: Some(41),
            made,
        },
    )
    .unwrap();
}

#[test]
fn a_bad_old_release_settled_late_does_not_halt_the_new_one() {
    let mut fx = nix_fleet(|n| {
        // generation 42 runs, unhealthy, from a switch to an older release
        *n.generation.borrow_mut() = 42;
    });
    let (cfg, st, clk) = setup("old-release");
    st.set_pending(
        "DV-14",
        &flynnos_mcp::fleet::state::Pending {
            target: v(19),
            prev: v(18),
            pikvm: false,
            mac: false,
            generation: Some(41),
            made: Some(42),
        },
    )
    .unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "Falcon"), Outcome::Failed(_)),
        "{}",
        r.line()
    );
    assert!(fx.touched("Falcon", "--switch-generation 41 "));
    assert!(st.halted(v(19)).is_some(), "the old one is halted");
    assert!(st.halted(v(22)).is_none() && !r.halted, "{}", r.line());
    assert!(
        matches!(out(&r, "ARCADE"), Outcome::Updated(_)),
        "{}",
        r.line()
    );
}

#[test]
fn a_rebuild_made_by_hand_is_never_undone() {
    let mut fx = nix_fleet(|n| *n.generation.borrow_mut() = 45);
    let (cfg, st, clk) = setup("by-hand");
    open_switch(&st, 22, Some(42));
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "Falcon"), Outcome::Waiting(w) if w.contains("not made by the updater")),
        "{}",
        r.line()
    );
    assert!(!fx.touched("Falcon", "--switch-generation"));
    assert!(!fx.touched("Falcon", "checkout --"));
    assert!(st.pending("DV-14").is_none() && st.halted(v(22)).is_none());
    assert_eq!(fx.tickets.len(), 1);
}

#[test]
fn a_switch_that_never_landed_waits_and_halts_nothing() {
    // still on generation 41, with the old version and the service down
    let mut fx = nix_fleet(|n| n.now.replace(String::new()).clear());
    let (cfg, st, clk) = setup("never-landed");
    open_switch(&st, 22, None);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "Falcon"), Outcome::Waiting(w) if w.contains("did not take")),
        "{}",
        r.line()
    );
    assert!(!r.halted && st.halted(v(22)).is_none());
    assert!(st.pending("DV-14").is_none());
    assert!(!fx.touched("Falcon", "--switch-generation"));
}

#[test]
fn a_switch_that_never_ends_is_ticketed_once_and_stays_behind() {
    let mut fx = nix_fleet(|n| {
        n.switch_lost = Some(true);
        n.install_busy = true;
    });
    let (cfg, st, clk) = setup("never-ends");
    for (run, filed) in [(1, 0), (2, 0), (3, 1), (4, 1)] {
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert_eq!(fx.tickets.len(), filed, "run {run}: {}", r.line());
        // the new version is heard, but the record is open
        assert!(r.behind.iter().any(|b| b.name == "Falcon"), "{}", r.line());
    }
}

#[test]
fn a_switch_that_errors_without_a_new_generation_fails_and_halts() {
    let mut fx = nix_fleet(|n| n.switch_errors = true);
    let (cfg, st, clk) = setup("switch-errors");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "Falcon"), Outcome::Failed(w) if w.contains("nothing was rolled back")),
        "{}",
        r.line()
    );
    assert!(r.halted && st.halted(v(22)).is_some());
    assert!(!fx.touched("Falcon", "--switch-generation"));
}

#[test]
fn a_mac_whose_result_was_lost_but_is_healthy_is_not_restored() {
    let mut fx = with_mac(|m| m.lose_poll = true);
    let (cfg, st, clk) = setup("mac-lost-ok");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(
        out(&r, "MAC"),
        Outcome::Updated(MAC_OLD.into()),
        "{}",
        r.line()
    );
    assert!(!mac_rolled_back(&fx));
    assert!(st.pending("DV-7").is_none() && st.halted_mac(v(22)).is_none());
}

#[test]
fn a_mac_left_half_done_is_settled_after_a_restart() {
    for (tag, kora_down) in [("mac-settle", false), ("mac-settle-blind", true)] {
        let mut fx = with_mac(|m| {
            m.now.replace("0.3.22".into());
            m.kora_down_on_new = kora_down;
        });
        let (cfg, st, clk) = setup(tag);
        st.set_pending(
            "DV-7",
            &flynnos_mcp::fleet::state::Pending {
                target: v(22),
                prev: v(2),
                pikvm: false,
                mac: true,
                generation: None,
                made: None,
            },
        )
        .unwrap();
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert_eq!(
            st.pending("DV-7").is_some(),
            kora_down,
            "{tag}: {}",
            r.line()
        );
        assert_eq!(
            out(&r, "MAC") == Outcome::Current,
            !kora_down,
            "{tag}: {}",
            r.line()
        );
        assert!(!mac_rolled_back(&fx), "{tag}");
        assert!(st.halted_mac(v(22)).is_none(), "{tag}");
    }
}

#[test]
fn a_held_mac_gets_no_behind_ticket_in_a_halted_run() {
    let mut fx = with_mac(|_| {});
    let (cfg, st, clk) = setup("held-halted");
    std::fs::write(state_file("held-halted", "hold-mac"), "synthetic").unwrap();
    // one normal run, then the release is halted
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    st.halt(v(22), "synthetic").unwrap();
    for _ in 0..2 {
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(
            r.behind
                .iter()
                .any(|b| b.name == "MAC" && b.state == "held"),
            "{:?}",
            r.behind
        );
        later(&clk, 8 * 24);
    }
    assert!(
        !fx.tickets.iter().any(|t| t.1.contains("MAC")),
        "{:?}",
        fx.tickets
    );
}

#[test]
fn a_mac_download_ticket_that_failed_to_file_is_filed_later() {
    let mut fx = with_mac(|m| m.install_exit = 22);
    fx.file_fails = 1;
    let (cfg, st, clk) = setup("mac-ticket-later");
    for (run, filed) in [(1, 0), (2, 0), (3, 0), (4, 1), (5, 1)] {
        run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert_eq!(fx.tickets.len(), filed, "run {run}");
    }
}

/// FT-1582: a record of an unfinished install that cannot be read is not
/// "no record": nothing is installed over it.
#[test]
fn an_unreadable_pending_record_stops_only_its_device() {
    let mut fx = Fx::new(fleet());
    let (cfg, st, clk) = setup("unreadable-record");
    let state_dir = cfg.work_dir.parent().unwrap().join("state");
    let record = state_dir.join("installing-DV-5");
    std::fs::write(&record, "0.3").unwrap();
    for _ in 0..2 {
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert!(r.refused.is_none(), "{}", r.line());
        assert!(
            matches!(out(&r, "NUC"), Outcome::Waiting(_)),
            "{}",
            r.line()
        );
        assert!(matches!(
            out(&r, "SAW"),
            Outcome::Updated(_) | Outcome::Current
        ));
    }
    assert!(fx.cmds("NUC").is_empty(), "not touched");
    assert_eq!(fx.tickets.len(), 1, "{:?}", fx.tickets);
    assert!(
        fx.tickets[0].1.contains("delete installing-DV-5"),
        "{:?}",
        fx.tickets
    );
    assert!(fx.tickets[0].1.contains("other devices are updated"));
    // gone, then unreadable again: a new ticket
    std::fs::remove_file(&record).unwrap();
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    std::fs::write(&record, "0.3").unwrap();
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(fx.tickets.len(), 2, "{:?}", fx.tickets);
}

#[test]
fn an_unreadable_record_on_the_canary_stops_the_rollout_and_says_so() {
    let mut fx = Fx::new(fleet());
    let (cfg, st, clk) = setup("unreadable-canary");
    let state_dir = cfg.work_dir.parent().unwrap().join("state");
    std::fs::write(state_dir.join("installing-DV-1"), "0.3").unwrap();
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(r.refused.is_some(), "{}", r.line());
    assert!(fx.log.is_empty(), "no device was touched: {:?}", fx.log);
    assert!(
        fx.tickets[0].1.contains("no device is updated"),
        "{:?}",
        fx.tickets
    );
}

/// FT-1401: after a restore Kora refuses the app's new key, so it hears no
/// heartbeat. That is never a failed update or restore: the texts say a
/// restore was started and how to accept the key.
#[test]
fn a_restored_app_whose_new_key_kora_refuses_is_not_a_failure() {
    let mut fx = with_ha();
    fx.nodes[1].new_unhealthy = true;
    // once restored, Kora only has the heartbeat from before
    fx.nodes[1].hb_mode = "stale_after_restore";
    let (cfg, st, clk) = setup("ha-new-key");
    let mut runs = 0;
    while fx.tickets.is_empty() && runs < 10 {
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        let Outcome::Unreachable(w) = out(&r, "HA") else {
            panic!("run {runs}: {}", r.line())
        };
        assert!(w.contains(NEW_KEY), "{w}");
        assert!(w.contains("restore"), "{w}");
        assert!(!w.contains("not restored"), "{w}");
        assert!(w.contains("may not have run"), "{w}");
        assert!(w.contains(IF_WAITING), "{w}");
        later(&clk, 1);
        runs += 1;
    }
    assert_eq!(ha_count(&fx, "ha backups restore"), 1);
    assert_eq!(fx.tickets.len(), 1);
    let body = &fx.tickets[0].1;
    assert!(body.contains(NEW_KEY), "{body}");
    assert!(!body.contains("Nothing was restored"), "{body}");
    assert!(!body.contains("RESTORE ALSO FAILED"), "{body}");
    assert!(body.contains("may not have run"), "{body}");
    assert!(body.contains(IF_WAITING), "{body}");
}
