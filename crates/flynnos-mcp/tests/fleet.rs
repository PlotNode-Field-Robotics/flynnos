//! The Tentacle fleet updater (FT-1239) against fakes: devices, FlynnOS, GitHub
//! and the clock are all synthetic; nothing leaves the process.

use flynnos_mcp::fleet::release::{Github, sha256_hex};
use flynnos_mcp::fleet::rollout::{
    Clock, Config, Dev, Flynn, Hb, Out, Outcome, Question, Report, RunErr, run_once,
};
use flynnos_mcp::fleet::state::State;
use std::cell::{Cell, RefCell};
use std::path::Path;

const OLD: &str = "0.3.21";

struct Clk(Cell<i64>);
impl Clock for Clk {
    fn now_ms(&self) -> i64 {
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
    resolved: Cell<u32>,
    /// every commit sha the checks were given
    shas: RefCell<Vec<String>>,
    /// the release has no Mac build
    no_mac: bool,
    /// the Mac build's tarball, or only its installer, is not what was attested
    tamper_mac_tarball: bool,
    tamper_mac_install: bool,
}
impl Gh {
    fn good() -> Gh {
        Gh {
            on_main: true,
            attest_ok: true,
            tamper_tarball: false,
            tamper_install: false,
            moves: false,
            resolved: Cell::new(0),
            shas: RefCell::new(vec![]),
            no_mac: false,
            tamper_mac_tarball: false,
            tamper_mac_install: false,
        }
    }
}
impl Github for Gh {
    fn release_tags(&self) -> Result<Vec<String>, String> {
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
    fn attest(&self, _: &Path, _: &str, sha: &str) -> Result<(), String> {
        self.shas.borrow_mut().push(sha.into());
        if self.attest_ok {
            Ok(())
        } else {
            Err("no valid attestation".into())
        }
    }
    fn file_at_tag(&self, sha: &str, _: &str) -> Result<Vec<u8>, String> {
        self.shas.borrow_mut().push(sha.into());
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
    broken: bool,          // the new version never becomes healthy
    install_fails: bool,   // stops before tentacle.prev is refreshed
    fail_after_prev: bool, // stops after tentacle.prev holds the old version
    drop_on_install: bool, // the binary is replaced, then the device goes off
    break_conn: bool,      // the connection breaks, nothing is changed
    rollback_fails: bool,
    no_sudo: bool,          // a Mac whose login needs a password for admin rights
    on_battery: bool,       // a Mac that is not on mains power
    install_exit: i32, // a Mac install that stops with this exit before changing anything (curl's 7 ...)
    switch_then_fail: bool, // the program is replaced, then the installer fails
    dirty: &'static str,
    build_fails: bool,
    ha_latest: &'static str,
    // the Tentacle version Kora's heartbeat reports for an HA app ("": the app's own version)
    hb_tentacle: &'static str,
    hb_age_s: i64, // how old the heartbeat is (0: fresh)
    // state the fake changes
    now: RefCell<String>,
    prev: RefCell<String>,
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
            ha_latest: "",
            hb_tentacle: "",
            hb_age_s: 0,
            now: RefCell::new(version.unwrap_or("").to_owned()),
        }
    }
}

struct Fx {
    nodes: Vec<Node>,
    log: Vec<(String, String)>,
    tickets: Vec<(String, String)>,
    statuses: Vec<String>,
    comments: Vec<(String, String)>,
    asked: Vec<String>,
    subjects: Vec<String>,
    bodies: Vec<String>,
    hide_ask: bool,                 // the written question cannot be found by a lookup
    answer: Option<Option<String>>, // None: no question; Some(None): open; Some(Some(a))
    q_ours: bool,
    q_by_owner: bool,
}
impl Fx {
    fn new(nodes: Vec<Node>) -> Fx {
        Fx {
            nodes,
            log: vec![],
            tickets: vec![],
            statuses: vec![],
            comments: vec![],
            asked: vec![],
            subjects: vec![],
            bodies: vec![],
            hide_ask: false,
            answer: None,
            q_ours: true,
            q_by_owner: true,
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

impl Flynn for Fx {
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
    fn run(&mut self, dev: &Dev, cmd: &str, _why: &str, _l: u32) -> Result<Out, RunErr> {
        let n = self.nodes.iter().find(|n| n.id == dev.id).unwrap().clone();
        self.log.push((n.name.into(), cmd.into()));
        if n.off {
            return Err(RunErr::Off("does not answer".into()));
        }
        let ok = |s: String| {
            Ok(Out {
                exit: 0,
                stdout: s,
                stderr: String::new(),
            })
        };
        let fail = |c: i32, e: &str| {
            Ok(Out {
                exit: c,
                stdout: String::new(),
                stderr: e.into(),
            })
        };
        let now = n.now.borrow().clone();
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
                s.push_str(&format!(
                    "tentacle={}\nactive=active\n",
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
            if n.install_exit != 0 && n.kind == "mac" {
                return fail(n.install_exit, "curl: (7) Failed to connect");
            }
            let node = self.nodes.iter_mut().find(|x| x.id == dev.id).unwrap();
            if n.break_conn {
                return Err(RunErr::Other("the connection broke".into()));
            }
            if n.install_fails {
                return fail(1, "curl: could not fetch");
            }
            *node.prev.borrow_mut() = now.clone();
            let saved = "FLEET_PREV_SAVED\n".to_owned();
            if n.fail_after_prev {
                return Ok(Out {
                    exit: 1,
                    stdout: saved,
                    stderr: "install.sh: boom".into(),
                });
            }
            *node.now.borrow_mut() = "0.3.22".into();
            if n.switch_then_fail {
                return Ok(Out {
                    exit: 1,
                    stdout: saved,
                    stderr: "install.sh: could not load the job".into(),
                });
            }
            if n.drop_on_install {
                node.off = true;
                return Err(RunErr::Off("the device went off".into()));
            }
            return ok(saved);
        }
        if cmd.contains("tentacle.prev /usr/local/bin/tentacle") || cmd.contains("kickstart -k") {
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
                fail(1, "hash mismatch in fixed-output derivation")
            } else {
                ok(String::new())
            };
        }
        if cmd.contains("nixos-rebuild switch --flake") {
            self.nodes
                .iter()
                .find(|x| x.id == dev.id)
                .unwrap()
                .now
                .replace("0.3.22".into());
            return ok(String::new());
        }
        if cmd.contains("switch --rollback") {
            if n.rollback_fails {
                return fail(1, "nixos-rebuild: could not switch");
            }
            self.nodes
                .iter()
                .find(|x| x.id == dev.id)
                .unwrap()
                .now
                .replace(OLD.into());
            return ok(String::new());
        }
        if cmd.starts_with("ha addons --raw-json") || cmd.contains("ha store reload") {
            return ok(r#"{"result":"ok","data":{"addons":[{"slug":"core_ssh"},{"slug":"a1b2c3d4_flynnos_tentacle"}]}}"#.into());
        }
        if cmd.starts_with("ha addons info") {
            let cur = if now.is_empty() {
                "0.1.7".to_owned()
            } else {
                now
            };
            let upd = cur != n.ha_latest;
            return ok(format!(
                r#"{{"result":"ok","data":{{"version":"{cur}","version_latest":"{}","update_available":{upd},"state":"started","options":{{"device_id":"DV-9"}}}}}}"#,
                n.ha_latest
            ));
        }
        if cmd.starts_with("ha addons update") {
            self.nodes
                .iter()
                .find(|x| x.id == dev.id)
                .unwrap()
                .now
                .replace(n.ha_latest.into());
            return ok(String::new());
        }
        ok(String::new())
    }
    fn heartbeat(&mut self, id: &str) -> Result<Option<Hb>, String> {
        let n = self.nodes.iter().find(|n| n.id == id).unwrap();
        let v = n.now.borrow().clone();
        // a broken release never sends a heartbeat: Kora still has the old one
        let shown = if n.broken {
            OLD.to_owned()
        } else if !n.hb_tentacle.is_empty() {
            n.hb_tentacle.to_owned()
        } else {
            v
        };
        Ok(Some(Hb {
            version: shown,
            age_s: if n.hb_age_s > 0 { n.hb_age_s } else { 5 },
        }))
    }
    fn file_ticket(&mut self, key: &str, subject: &str, body: &str) -> Result<(), String> {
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
            by_owner: self.q_by_owner,
        }))
    }
    fn ask(&mut self, _k: &str, nonce: &str, s: &str, b: &str) -> Result<(), String> {
        self.asked.push(nonce.into());
        self.subjects.push(s.into());
        self.bodies.push(b.into());
        self.answer = Some(None);
        Ok(())
    }
    fn find_ask(&mut self, nonce: &str) -> Result<Option<String>, String> {
        let seen = self.asked.iter().any(|n| n == nonce);
        Ok((seen && !self.hide_ask).then(|| "FT-9000".to_owned()))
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
        fx.touched("ARCADE", "tentacle.prev /usr/local/bin/tentacle"),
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

#[test]
fn the_ha_app_waits_for_flynns_tap_and_never_restarts_ha() {
    let mut fx = with_ha();
    let (cfg, st, clk) = setup("ha");
    // run 1: asks, changes nothing
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Waiting(_)), "{}", r.line());
    assert_eq!(fx.asked.len(), 1);
    assert!(!fx.touched("HA", "ha addons update"));
    // run 2: still waiting, not asked again
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Waiting(_)));
    assert_eq!(fx.asked.len(), 1);
    // "not now" changes nothing
    fx.answer = Some(Some("not now".into()));
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Waiting(_)));
    assert!(!fx.touched("HA", "ha addons update"));
    // approve: update, options, restart, health
    fx.answer = Some(Some("approve".into()));
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
    let c = fx.cmds("HA");
    let upd = c
        .iter()
        .position(|x| x.starts_with("ha addons update"))
        .unwrap();
    let opt = c.iter().position(|x| x.contains("/options")).unwrap();
    let rst = c
        .iter()
        .position(|x| x.starts_with("ha addons restart"))
        .unwrap();
    assert!(upd < opt && opt < rst);
    for cmd in &c {
        for line in cmd.lines().filter(|l| l.starts_with("ha ")) {
            assert!(
                line.starts_with("ha addons") || line.starts_with("ha store reload"),
                "{line}"
            );
        }
        assert!(!cmd.contains("ha core") && !cmd.contains("ha host"));
    }
}

// ---- FT-1287: the HA app is only current when its Tentacle is ----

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
    // nothing was asked and nothing was changed: there is no app update to approve
    assert!(fx.asked.is_empty());
    assert!(!fx.touched("HA", "ha addons update"));
    assert!(!fx.touched("HA", "ha addons restart"));
}

#[test]
fn an_ha_app_running_the_release_or_newer_is_current() {
    for hb in ["0.3.22", "0.3.30"] {
        let mut fx = ha_no_app_update(hb);
        let (cfg, st, clk) = setup(&format!("ha-current-{hb}"));
        let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
        assert_eq!(out(&r, "HA"), Outcome::Current, "{hb}: {}", r.line());
        assert!(fx.asked.is_empty());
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
    assert!(!c.iter().any(|x| x.contains("switch --rollback")));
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
    assert!(fx.touched("Falcon", "switch --rollback"));
    assert!(!fx.touched("Falcon", "commit -q"));
    assert_eq!(fx.tickets.len(), 1);
}

// ---- review fixes: rollback only when it is safe ----

fn rolled_back(fx: &Fx, name: &str) -> bool {
    fx.touched(name, "tentacle.prev /usr/local/bin/tentacle")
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
    // the connection broke mid-install: what happened is unknown, so a
    // rollback is tried, but tentacle.prev is not the running version
    let mut nodes = fleet();
    nodes[1].break_conn = true;
    nodes[1].prev.replace("0.3.10".into());
    let mut fx = Fx::new(nodes);
    let (cfg, st, clk) = setup("staleprev");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Failed(why) = out(&r, "ARCADE") else {
        panic!("{}", r.line())
    };
    assert!(why.contains("RESTORE FAILED (exit 6)"), "{why}");
    assert_eq!(*fx.nodes[1].now.borrow(), OLD, "the binary was not touched");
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
        .find(|c| c.contains("switch --rollback"))
        .unwrap()
        .to_owned();
    assert!(!rb.contains("set -e"));
    assert!(
        rb.find("switch --rollback").unwrap() < rb.find("checkout -- tentacle-pin.json").unwrap()
    );
}

// ---- review fixes: the HA approval cannot be forged ----

#[test]
fn a_forged_or_relayed_approval_does_not_update_the_ha_app() {
    // a lookalike question with a yes already on it exists before the updater asks
    let mut fx = with_ha();
    fx.answer = Some(Some("approve".into()));
    let (cfg, st, clk) = setup("ha-forged");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Waiting(_)), "{}", r.line());
    assert_eq!(fx.asked.len(), 1, "the updater asked for itself");
    assert_eq!(fx.asked[0].len(), 32, "with a random nonce in the title");
    assert!(!fx.touched("HA", "ha addons update"));
    assert_eq!(st.ha_ask("DV-9", "0.1.8").as_deref(), Some("FT-9000"));

    // an item that is not the updater's own
    fx.answer = Some(Some("approve".into()));
    fx.q_ours = false;
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Waiting(_)));
    assert!(
        !fx.touched("HA", "ha addons update"),
        "a lookalike was accepted"
    );

    // a relayed yes, or a yes from an agent: not owner proof
    fx.q_ours = true;
    fx.q_by_owner = false;
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    let Outcome::Waiting(w) = out(&r, "HA") else {
        panic!("{}", r.line())
    };
    assert!(w.contains("not written by the owner"), "{w}");
    assert!(
        !fx.touched("HA", "ha addons update"),
        "a relayed yes was accepted"
    );

    // the owner's own yes on the updater's own question does it
    fx.q_by_owner = true;
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Updated(_)), "{}", r.line());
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

// ---- the ask must be short, findable and never repeated blindly (FT-1239) ----

#[test]
fn the_ask_subject_is_short_and_holds_the_whole_nonce() {
    let mut fx = with_ha();
    let (cfg, st, clk) = setup("ha-subject");
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(fx.subjects.len(), 1);
    assert!(fx.subjects[0].chars().count() <= 80, "{}", fx.subjects[0]);
    assert!(fx.subjects[0].contains(&fx.asked[0]));
    assert!(
        fx.bodies[0].contains(&fx.asked[0]),
        "the nonce is in the body too"
    );
    // the longest plausible version string (20 characters) with a real-length nonce
    let long = flynnos_mcp::fleet::rollout::ha_ask_subject(
        "10000.20000.30000-rc.99",
        "0123456789abcdef0123456789abcdef",
    );
    assert!(long.chars().count() <= 80, "{long}");
}

#[test]
fn asked_but_not_found_is_not_asked_again_next_run() {
    let mut fx = with_ha();
    fx.hide_ask = true;
    let (cfg, st, clk) = setup("ha-unconfirmed-noask");
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(
        matches!(out(&r, "HA"), Outcome::Unreachable(_)),
        "{}",
        r.line()
    );
    assert_eq!(fx.asked.len(), 1);
    let m = st.ha_unconfirmed("DV-9", "0.1.8").expect("marker kept");
    assert_eq!(m.nonce, fx.asked[0]);
    assert!(st.ha_ask("DV-9", "0.1.8").is_none());
    // the next runs, 30 minutes apart: still nothing found, still one question
    for _ in 0..3 {
        clk.0.set(clk.0.get() + 30 * 60 * 1000);
        run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    }
    assert_eq!(fx.asked.len(), 1, "asked again blindly");
    // a day later a lookup that clearly finds nothing may ask once more
    clk.0.set(clk.0.get() + 24 * 60 * 60 * 1000);
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(fx.asked.len(), 2);
    clk.0.set(clk.0.get() + 30 * 60 * 1000);
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert_eq!(fx.asked.len(), 2, "at most once a day");
}

#[test]
fn an_unconfirmed_ask_is_found_next_run_and_its_id_saved() {
    let mut fx = with_ha();
    fx.hide_ask = true;
    let (cfg, st, clk) = setup("ha-unconfirmed-found");
    run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(st.ha_unconfirmed("DV-9", "0.1.8").is_some());
    // the question becomes findable
    fx.hide_ask = false;
    clk.0.set(clk.0.get() + 30 * 60 * 1000);
    let r = run_once(&cfg, &mut fx, &Gh::good(), &clk, &st);
    assert!(matches!(out(&r, "HA"), Outcome::Waiting(_)), "{}", r.line());
    assert_eq!(fx.asked.len(), 1, "no second question");
    assert_eq!(st.ha_ask("DV-9", "0.1.8").as_deref(), Some("FT-9000"));
    assert!(
        st.ha_unconfirmed("DV-9", "0.1.8").is_none(),
        "marker cleared"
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
    assert!(fx.touched("MAC", "launchctl kickstart -k system/org.flynnos.tentacle"));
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
        assert!(!fx.touched("MAC", "kickstart"), "{case}: no rollback");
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
    // heard long ago is not "heard": an old heartbeat does not count either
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
        matches!(out(&r, "ODD"), Outcome::Skipped(_)),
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
