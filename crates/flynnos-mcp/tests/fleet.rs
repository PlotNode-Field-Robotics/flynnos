//! The Tentacle fleet updater (FT-1239) against fakes: devices, FlynnOS, GitHub
//! and the clock are all synthetic; nothing leaves the process.

use flynnos_mcp::fleet::release::{Github, Version, sha256_hex};
use flynnos_mcp::fleet::rollout::{
    Clock, Config, Dev, Flynn, Hb, Out, Outcome, Question, Report, RunErr, run_once,
};
use flynnos_mcp::fleet::state::State;
use std::cell::{Cell, RefCell};
use std::path::Path;

const NEW: Version = Version(0, 3, 22);
const OLD: &str = "0.3.21";

struct Clk(Cell<i64>);
impl Clock for Clk {
    fn now_ms(&self) -> i64 {
        self.0.get()
    }
    fn sleep(&self, s: u64) {
        self.0.set(self.0.get() + (s as i64) * 1000);
    }
}

struct Gh {
    on_main: bool,
    attest_ok: bool,
    tamper_tarball: bool,
    tamper_install: bool,
}
impl Gh {
    fn good() -> Gh {
        Gh {
            on_main: true,
            attest_ok: true,
            tamper_tarball: false,
            tamper_install: false,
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
    fn tag_on_main(&self, _: &str) -> Result<bool, String> {
        Ok(self.on_main)
    }
    fn download(&self, _: &str, names: &[String], dir: &Path) -> Result<(), String> {
        let mut sums = String::new();
        for n in names.iter().filter(|n| n.ends_with(".tar.gz")) {
            let body = format!("tarball {n}");
            sums.push_str(&format!("{}  {n}\n", sha256_hex(body.as_bytes())));
            let on_disk = if self.tamper_tarball {
                "evil".to_owned()
            } else {
                body
            };
            std::fs::write(dir.join(n), on_disk).unwrap();
        }
        std::fs::write(dir.join("SHA256SUMS"), sums).unwrap();
        Ok(())
    }
    fn attest(&self, _: &Path, _: &str) -> Result<(), String> {
        if self.attest_ok {
            Ok(())
        } else {
            Err("no valid attestation".into())
        }
    }
    fn file_at_tag(&self, _: &str, _: &str) -> Result<Vec<u8>, String> {
        Ok(b"install.sh body".to_vec())
    }
    fn tar_member(&self, _: &Path, _: &str) -> Result<Vec<u8>, String> {
        Ok(if self.tamper_install {
            b"other".to_vec()
        } else {
            b"install.sh body".to_vec()
        })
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
    kind: &'static str, // linux pikvm nixos ha
    arch: &'static str,
    version: Option<&'static str>,
    off: bool,
    broken: bool, // the new version never becomes healthy
    install_fails: bool,
    dirty: &'static str,
    build_fails: bool,
    ha_latest: &'static str,
    // state the fake changes
    now: RefCell<String>,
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
            version,
            off: false,
            broken: false,
            install_fails: false,
            dirty: "",
            build_fails: false,
            ha_latest: "",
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
    answer: Option<Option<String>>, // None: no question; Some(None): open; Some(Some(a))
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
            answer: None,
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
        if cmd.contains("echo \"arch=") {
            let mut s = format!("arch={}\n", n.arch);
            match n.kind {
                "nixos" => s.push_str("nixos=1\n"),
                "pikvm" => s.push_str("pikvm=1\n"),
                "ha" => s.push_str("ha=1\n"),
                _ => {}
            }
            if n.kind != "ha" {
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
        if cmd.contains("sha256sum -c --strict") {
            if n.install_fails {
                return fail(1, "boom");
            }
            *n.now.borrow_mut() = "0.3.22".into();
            self.nodes
                .iter()
                .find(|x| x.id == dev.id)
                .unwrap()
                .now
                .replace("0.3.22".into());
            return ok(String::new());
        }
        if cmd.contains("tentacle.prev /usr/local/bin/tentacle") {
            self.nodes
                .iter()
                .find(|x| x.id == dev.id)
                .unwrap()
                .now
                .replace(OLD.into());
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
        let shown = if n.broken { OLD.to_owned() } else { v };
        Ok(Some(Hb {
            version: shown,
            age_s: 5,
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
    fn question(&mut self, _t: &str) -> Result<Option<Question>, String> {
        Ok(self.answer.clone().map(|a| Question {
            id: "FT-9000".into(),
            answer: a,
        }))
    }
    fn ask(&mut self, _k: &str, token: &str, _s: &str, _b: &str) -> Result<(), String> {
        self.asked.push(token.into());
        self.answer = Some(None);
        Ok(())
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
        at("status --porcelain") < at("tentacle-pin.json")
            && at("tentacle-pin.json") < at("nixos-rebuild build")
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
    assert!(!fx.touched("Falcon", "tentacle-pin.json"));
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
