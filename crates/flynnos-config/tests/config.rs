//! flynnos-config: parse, merge, plan, apply, generations, rollback, --try,
//! migrate. Synthetic data only; every test works in its own temp dir.

use flynnos_config::apply::{self, Env, Error, Opts, Targets};
use flynnos_config::migrate::{self, Sources};
use flynnos_config::model::Config;
use flynnos_config::plan::Impact;
use flynnos_config::store::Store;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

static N: AtomicU32 = AtomicU32::new(0);

struct Tmp(PathBuf);
impl Tmp {
    fn new() -> Tmp {
        let p = std::env::temp_dir().join(format!(
            "flynnos-config-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    fn path(&self, s: &str) -> PathBuf {
        self.0.join(s)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const BASE: &str = r#"
schema = 1

[home]
time_zone = "America/Phoenix"

[service]
data_dir = "/var/lib/flynnos-test"

[service.log]
level = "info"
format = "json"

[service.health]
listen = "127.0.0.1:7870"

[[device]]
id = "box"
plugin = "linux-host"
[device.ssh]
host = "box.example"

[machine.arcade]
runs = ["flynnosd"]

[machine.mac]
runs = ["flynnosd"]
[machine.mac.service.log]
level = "warn"
"#;

fn env(t: &Tmp, machine: &str) -> Env {
    Env {
        restart: |_| Ok(()),
        master: t.path("flynnos.toml"),
        state_dir: t.path("state"),
        targets: Targets {
            flynnosd: t.path("etc/flynnosd.toml"),
        },
        machine: machine.into(),
        author: "tester".into(),
    }
}

fn opts(now: i64) -> Opts {
    Opts {
        approved: true,
        now,
        ..Opts::default()
    }
}

fn setup(machine: &str, text: &str) -> (Tmp, Env) {
    let t = Tmp::new();
    let e = env(&t, machine);
    std::fs::write(&e.master, text).unwrap();
    (t, e)
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}

fn err(text: &str) -> String {
    match Config::parse(text) {
        Err(e) => e.to_string(),
        Ok(c) => c.check().expect_err("should be refused").to_string(),
    }
}

// ---- parse and check ----

#[test]
fn base_file_is_fine() {
    Config::parse(BASE).unwrap().check().unwrap();
}

#[test]
fn schema_is_required_and_known_keys_only() {
    assert!(err("[home]\ntime_zone = \"UTC\"").contains("schema"));
    assert!(err("schema = 2").contains("must be 1"));
    assert!(err("schema = 1\nbogus = 1").contains("bogus"));
    assert!(err("schema = 1\n[home]\nzone = 1").contains("home.zone"));
    assert!(err("schema = 1\n[machine.Mac]").contains("machine name"));
    assert!(err("schema = 1\n[machine.mac]\nruns = [\"toaster\"]").contains("runs"));
    assert!(err("schema = 1\n[machine.mac]\nschema = 1").contains("machine.mac.schema"));
}

#[test]
fn a_section_of_the_removed_mac_app_says_to_delete_it() {
    for (text, at) in [
        ("[connectors.arcade]\nhost = \"a\"", "connectors"),
        ("[portal]\nx = 1", "portal"),
        ("[machine.mac.portal]\nx = 1", "machine.mac.portal"),
    ] {
        let e = err(&format!("schema = 1\n{text}"));
        assert!(
            e.starts_with(at) && e.contains("delete this section"),
            "{e}"
        );
    }
    let e = err("schema = 1\n[machine.mac]\nruns = [\"portal\"]");
    assert!(
        e.starts_with("machine.mac.runs") && e.contains("delete it"),
        "{e}"
    );
}

#[test]
fn time_zone_belongs_in_home() {
    let e = err("schema = 1\n[service]\ntime_zone = \"UTC\"");
    assert!(e.contains("[home]"), "{e}");
    let e = err("schema = 1\n[service]\ndevice = []");
    assert!(e.contains("[[device]]"), "{e}");
}

#[test]
fn real_types_have_the_last_word() {
    let e = err("schema = 1\n[service.log]\nlevel = \"loud\"");
    assert!(e.contains("log.level"), "{e}");
    assert!(e.contains("flynnosd.toml"), "{e}");
    let e = err("schema = 1\n[home]\ntime_zone = \"Mars/Olympus\"");
    assert!(e.contains("time_zone"), "{e}");
    // an error inside a machine override is found too
    let e = err("schema = 1\n[machine.a.service.log]\nlevel = \"loud\"");
    assert!(e.contains("machine `a`"), "{e}");
}

#[test]
fn secrets_are_named_never_written() {
    for bad in [
        "[service]\n[service.remote]\npublic_url = \"https://m.example\"\napi_token = \"abc\"",
        "[service.example]\nhost = \"ghp_abcdefghijklmnopqrstuvwxyz0123456789\"",
        "[service.example]\nhost = \"a8f3c91d77e2b04a5c6d8e9f0a1b2c3d4e5f6a7b8c9d\"",
        "[[device]]\nid = \"x\"\nplugin = \"linux-host\"\npassword = \"hunter2\"",
        "[service.example]\nhost = \"-----BEGIN OPENSSH PRIVATE KEY-----\"",
    ] {
        let e = err(&format!("schema = 1\n{bad}"));
        assert!(e.contains("secret"), "{bad}: {e}");
    }
    // a credential is a name, and that is fine
    let ok = "schema = 1\n[[device]]\nid = \"ha\"\nplugin = \"linux-host\"\n[device.native]\nurl = \"http://ha.example:8123\"\ncredential = \"ha.admin-token\"\n[device.ssh]\nhost = \"ha.example\"";
    Config::parse(ok).unwrap();
}

#[test]
fn ha_export_lives_under_service_and_names_its_password_file() {
    let text = "schema = 1\n[service.ha_export]\nenabled = true\nhost = \"mqtt.example\"\nusername = \"flynnos\"\npassword_file = \"/etc/flynnos/mqtt-password\"\n";
    let c = Config::parse(text).unwrap();
    let r = c.resolve("arcade").unwrap();
    let d = &r.components[0];
    assert_eq!(d.name, "flynnosd");
    assert!(d.text.contains("[ha_export]"), "{}", d.text);
    assert!(
        d.text
            .contains("password_file = \"/etc/flynnos/mqtt-password\"")
    );
    // the value itself can never be written here
    let e = err("schema = 1\n[service.ha_export]\nusername = \"u\"\npassword = \"hunter2\"");
    assert!(e.contains("secret"), "{e}");
    // and the real type has the last word on the other keys
    let e = err("schema = 1\n[service.ha_export]\nport = 0");
    assert!(e.contains("ha_export.port"), "{e}");
}

#[test]
fn the_records_section_is_checked_by_the_real_type() {
    let ok = "schema = 1\n[service.records]\nquiet_min = 45\nhandoff_expire_h = 48\nimport_agents = [\"copy\"]\n[service.records.rule_scopes]\ndesk-a = [\"all\", \"pm\", \"PJ-3\"]";
    Config::parse(ok).unwrap().check().unwrap();
    let e = err("schema = 1\n[service.records]\nquiet_min = 0");
    assert!(e.contains("records.quiet_min"), "{e}");
    let e = err("schema = 1\n[service.records]\nwat = 1");
    assert!(e.contains("records.wat"), "{e}");
    let e = err("schema = 1\n[service.records.rule_scopes]\ndesk-a = [\"everyone\"]");
    assert!(e.contains("records.rule_scopes.desk-a"), "{e}");
}

#[test]
fn the_sextant_section_is_checked_by_the_real_type() {
    let ok = "schema = 1\n[service.sextant]\ngate = \"warn\"\nstale_after_min = 120\ncard_key = \"sextant-card-key\"";
    Config::parse(ok).unwrap().check().unwrap();
    // the secret's name is fine; a key written in its place is not
    let e = err("schema = 1\n[service.sextant]\ncard_key = \"not a name!\"");
    assert!(e.contains("sextant.card_key"), "{e}");
    let e = err("schema = 1\n[service.sextant]\ngate = \"strict\"");
    assert!(e.contains("sextant.gate"), "{e}");
    let e = err("schema = 1\n[service.sextant]\nretention_days = 0");
    assert!(e.contains("sextant.retention_days"), "{e}");
    let e = err("schema = 1\n[service.sextant]\nwat = 1");
    assert!(e.contains("sextant.wat"), "{e}");
    // changing the gate is a restart, not a yes
    let (_t, e) = setup("arcade", BASE);
    apply::apply(&e, &opts(1)).unwrap();
    std::fs::write(
        &e.master,
        BASE.replace(
            "[[device]]",
            "[service.sextant]\ngate = \"enforce\"\n\n[[device]]",
        ),
    )
    .unwrap();
    let plan = apply::preview(&e).unwrap();
    let line = plan.lines.iter().find(|l| l.key == "sextant.gate").unwrap();
    assert_eq!(line.impact, Impact::Restart);
    assert!(!plan.needs_yes());
}

// ---- merge ----

#[test]
fn machine_overrides_merge_by_one_rule() {
    let text = format!("{BASE}\n[machine.arcade.service.log]\nlevel = \"debug\"\n");
    let c = Config::parse(&text).unwrap();
    let arcade = c.resolve("arcade").unwrap();
    assert_eq!(arcade.components.len(), 1);
    let f = &arcade.components[0];
    assert_eq!(f.name, "flynnosd");
    let log = f.table["log"].as_table().unwrap();
    assert_eq!(log["level"].as_str(), Some("debug"), "scalar replaced");
    assert_eq!(log["format"].as_str(), Some("json"), "sibling kept");
    assert_eq!(f.table["time_zone"].as_str(), Some("America/Phoenix"));
    assert!(f.table.contains_key("device"));
    assert!(f.text.starts_with("# Generated by `flynnos apply`"));

    let mac = c.resolve("mac").unwrap();
    assert_eq!(mac.components.len(), 1);
    assert_eq!(mac.components[0].name, "flynnosd");
    let level = mac.components[0].table["log"]["level"].as_str();
    assert_eq!(level, Some("warn"), "each machine gets its own overrides");
    assert!(
        c.resolve("iphone")
            .unwrap_err()
            .to_string()
            .contains("known: arcade, mac")
    );
}

#[test]
fn lists_replace_whole() {
    let text = "schema = 1\n[[device]]\nid = \"a\"\nplugin = \"linux-host\"\n[device.ssh]\nhost = \"a.example\"\n[[device]]\nid = \"b\"\nplugin = \"linux-host\"\n[device.ssh]\nhost = \"b.example\"\n[machine.m]\n[[machine.m.device]]\nid = \"c\"\nplugin = \"linux-host\"\n[machine.m.device.ssh]\nhost = \"c.example\"\n";
    let c = Config::parse(text).unwrap();
    let r = c.resolve("m").unwrap();
    let devs = r.components[0].table["device"].as_array().unwrap();
    assert_eq!(devs.len(), 1);
    assert_eq!(devs[0]["id"].as_str(), Some("c"));
}

#[test]
fn no_machines_declared_means_base_for_any_name() {
    let c = Config::parse("schema = 1\n[home]\ntime_zone = \"UTC\"").unwrap();
    assert_eq!(c.resolve("anything").unwrap().components.len(), 1);
}

// ---- apply ----

#[test]
fn first_apply_writes_atomically_and_records_generation_one() {
    let (_t, e) = setup("arcade", BASE);
    let plan = apply::preview(&e).unwrap();
    assert!(plan.changed());
    assert!(plan.needs_yes(), "devices are new");
    let out = apply::apply(&e, &opts(1000)).unwrap();
    assert_eq!(out.generation, Some(1));
    let written = read(&e.targets.flynnosd);
    flynnosd::config::Config::parse(&written).unwrap();
    let s = Store::new(&e.state_dir);
    let g = s.load(1).unwrap();
    assert_eq!(
        (g.kind.as_str(), g.parent, g.author.as_str()),
        ("apply", None, "tester")
    );
    assert_eq!(g.master, BASE);
    // no temp files left behind
    let left: Vec<_> = std::fs::read_dir(e.targets.flynnosd.parent().unwrap())
        .unwrap()
        .flatten()
        .map(|x| x.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, ["flynnosd.toml"]);
    // second apply: nothing to do
    let out = apply::apply(&e, &opts(1001)).unwrap();
    assert_eq!(out.generation, None);
    assert!(apply::preview(&e).unwrap().lines.is_empty());
}

#[test]
fn needs_yes_blocks_until_approved() {
    let (_t, e) = setup("arcade", BASE);
    let o = Opts {
        approved: false,
        now: 1,
        ..Opts::default()
    };
    assert_eq!(apply::apply(&e, &o).unwrap_err(), Error::NeedsYes);
    assert!(!e.targets.flynnosd.exists());
    assert!(Store::new(&e.state_dir).list().is_empty());
}

#[test]
fn impacts_are_per_line() {
    let (_t, e) = setup("arcade", BASE);
    apply::apply(&e, &opts(1)).unwrap();
    std::fs::write(
        &e.master,
        BASE.replace("level = \"info\"", "level = \"debug\""),
    )
    .unwrap();
    let plan = apply::preview(&e).unwrap();
    assert_eq!(plan.lines.len(), 1);
    assert_eq!(plan.lines[0].key, "log.level");
    assert_eq!(plan.lines[0].impact, Impact::Restart);
    assert!(!plan.needs_yes());
    assert!(plan.render().contains("log.level"));
    assert!(plan.render().contains("RESTART"));
    // a new remote client is a new door: needs a yes
    let with_remote = BASE.replace(
        "[[device]]",
        "[service.remote]\npublic_url = \"https://mcp.example\"\n\n[[device]]",
    );
    std::fs::write(&e.master, with_remote).unwrap();
    let plan = apply::preview(&e).unwrap();
    assert!(
        plan.lines
            .iter()
            .any(|l| l.key.starts_with("remote") && l.impact == Impact::NeedsYes)
    );
    let o = Opts {
        approved: false,
        now: 2,
        ..Opts::default()
    };
    assert_eq!(apply::apply(&e, &o).unwrap_err(), Error::NeedsYes);
}

#[test]
fn expect_must_match_the_preview() {
    let (_t, e) = setup("arcade", BASE);
    let plan = apply::preview(&e).unwrap();
    let mut o = opts(1);
    o.expect = Some("0000000000000000".into());
    assert!(matches!(
        apply::apply(&e, &o),
        Err(Error::PlanChanged { .. })
    ));
    o.expect = Some(plan.hash);
    apply::apply(&e, &o).unwrap();
}

#[test]
fn a_bad_file_never_reaches_disk() {
    let (_t, e) = setup("arcade", &BASE.replace("\"info\"", "\"loud\""));
    assert!(matches!(apply::apply(&e, &opts(1)), Err(Error::Problem(_))));
    assert!(!e.targets.flynnosd.exists());
    assert!(Store::new(&e.state_dir).list().is_empty());
}

#[test]
fn a_failed_write_puts_earlier_files_back() {
    let (t, e) = setup("arcade", BASE);
    apply::apply(&e, &opts(1)).unwrap();
    let second = BASE.replace("\"info\"", "\"debug\"");
    std::fs::write(&e.master, &second).unwrap();
    apply::apply(&e, &opts(2)).unwrap();
    let before = read(&e.targets.flynnosd);
    assert!(before.contains("debug"));
    // a rollback writes flynnosd.toml first, then flynnos.toml; that one is a
    // link here, which is never written through, so the second write fails
    let real = t.path("real.toml");
    std::fs::rename(&e.master, &real).unwrap();
    std::os::unix::fs::symlink(&real, &e.master).unwrap();
    let r = apply::rollback(&e, Some(1), &opts(3))
        .unwrap_err()
        .to_string();
    assert!(r.contains("put back"), "{r}");
    assert_eq!(read(&e.targets.flynnosd), before);
    assert_eq!(read(&real), second);
    assert_eq!(
        Store::new(&e.state_dir).list().len(),
        2,
        "no generation for a failed rollback"
    );
}

#[test]
fn existing_matching_files_are_adopted_not_rewritten() {
    let (t, e) = setup("arcade", BASE);
    apply::apply(&e, &opts(1)).unwrap();
    // a second state dir, as on a fresh install over the same files
    let e2 = Env {
        state_dir: t.path("state2"),
        ..e.clone()
    };
    let before = std::fs::metadata(&e.targets.flynnosd)
        .unwrap()
        .modified()
        .unwrap();
    let out = apply::apply(&e2, &opts(2)).unwrap();
    assert_eq!(out.generation, Some(1));
    assert!(out.written.is_empty());
    assert_eq!(Store::new(&e2.state_dir).load(1).unwrap().kind, "adopt");
    assert_eq!(
        std::fs::metadata(&e.targets.flynnosd)
            .unwrap()
            .modified()
            .unwrap(),
        before
    );
}

#[test]
fn hand_edits_to_a_generated_file_show_as_changes() {
    let (_t, e) = setup("arcade", BASE);
    apply::apply(&e, &opts(1)).unwrap();
    let mut t = read(&e.targets.flynnosd);
    t.push_str("\n[store]\nsync = \"manual\"\n");
    std::fs::write(&e.targets.flynnosd, t).unwrap();
    let plan = apply::preview(&e).unwrap();
    assert!(plan.lines.iter().any(|l| l.key == "store.sync"));
}

// ---- rollback ----

#[test]
fn rollback_is_a_new_generation_and_never_touches_data() {
    let (t, e) = setup("arcade", BASE);
    let data = t.path("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("disc.seg"), b"records").unwrap();
    apply::apply(&e, &opts(10)).unwrap();
    let v2 = BASE.replace("level = \"info\"", "level = \"debug\"");
    std::fs::write(&e.master, &v2).unwrap();
    apply::apply(&e, &opts(20)).unwrap();
    assert!(read(&e.targets.flynnosd).contains("debug"));

    let plan = apply::preview_rollback(&e, Some(1)).unwrap();
    assert!(plan.lines.iter().any(|l| l.key == "log.level"));
    let out = apply::rollback(&e, Some(1), &opts(30)).unwrap();
    assert_eq!(out.generation, Some(3));
    assert!(read(&e.targets.flynnosd).contains("info"));
    assert_eq!(read(&e.master), BASE, "the file is the truth again");
    let s = Store::new(&e.state_dir);
    assert_eq!(s.list(), [1, 2, 3], "history is never erased");
    let g = s.load(3).unwrap();
    assert_eq!(
        (g.kind.as_str(), g.rollback_of, g.parent),
        ("rollback", Some(1), Some(2))
    );
    assert_eq!(s.load(2).unwrap().master, v2);
    // the unapplied-edits copy exists
    let saved: Vec<_> = std::fs::read_dir(e.state_dir.join("saved"))
        .unwrap()
        .collect();
    assert_eq!(
        saved.len(),
        2,
        "the old flynnos.toml and the file it replaced"
    );
    assert_eq!(std::fs::read(data.join("disc.seg")).unwrap(), b"records");
    // rolling back again to where we are is a no-op
    assert_eq!(
        apply::rollback(&e, Some(3), &opts(40)).unwrap().generation,
        None
    );
}

#[test]
fn rollback_default_is_the_one_before() {
    let (_t, e) = setup("arcade", BASE);
    assert!(apply::rollback(&e, None, &opts(1)).is_err());
    apply::apply(&e, &opts(1)).unwrap();
    std::fs::write(&e.master, BASE.replace("\"info\"", "\"warn\"")).unwrap();
    apply::apply(&e, &opts(2)).unwrap();
    apply::rollback(&e, None, &opts(3)).unwrap();
    assert!(read(&e.targets.flynnosd).contains("info"));
    assert!(
        apply::rollback(&e, Some(9), &opts(4))
            .unwrap_err()
            .to_string()
            .contains("no generation 9")
    );
}

#[test]
fn rollback_refuses_another_machines_generation() {
    let (_t, e) = setup("arcade", BASE);
    apply::apply(&e, &opts(1)).unwrap();
    let other = Env {
        machine: "mac".into(),
        ..e.clone()
    };
    assert!(
        apply::rollback(&other, Some(1), &opts(2))
            .unwrap_err()
            .to_string()
            .contains("arcade")
    );
}

// ---- --try ----

fn two_generations() -> (Tmp, Env) {
    let (t, e) = setup("arcade", BASE);
    apply::apply(&e, &opts(100)).unwrap();
    std::fs::write(&e.master, BASE.replace("\"info\"", "\"debug\"")).unwrap();
    (t, e)
}

#[test]
fn try_needs_a_generation_to_go_back_to() {
    let (_t, e) = setup("arcade", BASE);
    let mut o = opts(1);
    o.try_secs = Some(60);
    assert!(
        apply::apply(&e, &o)
            .unwrap_err()
            .to_string()
            .contains("--try needs a generation")
    );
    assert!(!e.targets.flynnosd.exists());
}

#[test]
fn try_kept_in_time_stays() {
    let (_t, e) = two_generations();
    let mut o = opts(200);
    o.try_secs = Some(120);
    let out = apply::apply(&e, &o).unwrap();
    assert_eq!((out.generation, out.try_deadline), (Some(2), Some(320)));
    assert_eq!(apply::try_left(&e, 250), Some((2, 70)));
    // nothing else can be applied meanwhile
    assert!(
        apply::apply(&e, &opts(210))
            .unwrap_err()
            .to_string()
            .contains("--try")
    );
    // not due yet
    assert_eq!(apply::revert_due(&e, 300).unwrap(), None);
    assert_eq!(apply::keep(&e, 300).unwrap(), 2);
    assert!(Store::new(&e.state_dir).is_kept(2));
    assert_eq!(apply::revert_due(&e, 9999).unwrap(), None);
    assert!(read(&e.targets.flynnosd).contains("debug"));
    assert!(apply::keep(&e, 301).is_err(), "nothing left to keep");
}

#[test]
fn try_that_runs_out_reverts_as_a_new_generation() {
    let (_t, e) = two_generations();
    let mut o = opts(200);
    o.try_secs = Some(120);
    apply::apply(&e, &o).unwrap();
    assert!(read(&e.targets.flynnosd).contains("debug"));
    assert_eq!(apply::revert_due(&e, 320).unwrap(), Some(3));
    assert!(read(&e.targets.flynnosd).contains("info"));
    let g = Store::new(&e.state_dir).load(3).unwrap();
    assert_eq!((g.kind.as_str(), g.rollback_of), ("revert", Some(1)));
    assert!(Store::new(&e.state_dir).pending().is_none());
    // the file on disk is gen 1's too, so the owner sees the revert
    assert!(read(&e.master).contains("\"info\""));
}

#[test]
fn keep_too_late_reverts() {
    let (_t, e) = two_generations();
    let mut o = opts(200);
    o.try_secs = Some(10);
    apply::apply(&e, &o).unwrap();
    let err = apply::keep(&e, 500).unwrap_err().to_string();
    assert!(err.contains("too late"), "{err}");
    assert!(read(&e.targets.flynnosd).contains("info"));
}

thread_local! {
    static RESTARTED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[test]
fn a_try_that_reverts_restarts_the_service_on_the_old_files() {
    let (_t, mut e) = two_generations();
    e.restart = |unit| {
        RESTARTED.with_borrow_mut(|r| r.push(unit.to_string()));
        Ok(())
    };
    let mut o = opts(200);
    o.try_secs = Some(120);
    apply::apply(&e, &o).unwrap();
    assert_eq!(apply::revert_due(&e, 300).unwrap(), None);
    assert!(
        RESTARTED.take().is_empty(),
        "an apply or a wait restarts nothing"
    );
    assert_eq!(apply::revert_due(&e, 320).unwrap(), Some(3));
    assert_eq!(RESTARTED.take(), ["flynnosd.service"]);

    // a restart that fails is said, and does not leave the try waiting
    e.restart = |_| Err("synthetic".into());
    std::fs::write(&e.master, BASE.replace("\"info\"", "\"debug\"")).unwrap();
    let mut o = opts(400);
    o.try_secs = Some(120);
    apply::apply(&e, &o).unwrap();
    let err = apply::revert_now(&e, 410).unwrap_err().to_string();
    assert!(err.contains("did not restart: synthetic"), "{err}");
    assert!(read(&e.targets.flynnosd).contains("info"));
    assert!(Store::new(&e.state_dir).pending().is_none());
}

/// The real hook, through the CLI, with a stand-in `systemctl` on PATH.
#[cfg(target_os = "linux")]
#[test]
fn cli_try_with_restart_restarts_again_when_it_goes_back() {
    let t = Tmp::new();
    let bin = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/bin");
    let path = format!("{bin}:{}", std::env::var("PATH").unwrap());
    let log = t.path("systemctl.log");
    let run = |args: &[&str], failed: &str| {
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_flynnos"))
            .args(args)
            .arg("--config")
            .arg(t.path("flynnos.toml"))
            .arg("--state-dir")
            .arg(t.path("state"))
            .arg("--flynnosd-target")
            .arg(t.path("out/flynnosd.toml"))
            .args(["--machine", "arcade"])
            .env("PATH", &path)
            .env("FAKE_SYSTEMCTL_LOG", &log)
            .env("FAKE_SYSTEMCTL_FAILED", failed)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    std::fs::write(t.path("flynnos.toml"), BASE).unwrap();
    run(&["apply", "--yes"], "");
    let trial = BASE.replace("\"info\"", "\"debug\"");
    for (failed, back) in [
        (
            "",
            "try-restart flynnosd.service\nis-active --quiet flynnosd.service\n",
        ),
        (
            "1",
            "reset-failed flynnosd.service\nrestart flynnosd.service\n",
        ),
    ] {
        std::fs::write(t.path("flynnos.toml"), &trial).unwrap();
        run(&["apply", "--yes", "--try", "600", "--restart"], "");
        assert_eq!(read(&log), "try-restart flynnosd.service\n");
        std::fs::remove_file(&log).unwrap();
        run(&["revert-now"], failed);
        assert_eq!(
            read(&log),
            format!(
                "show -p LoadState --value flynnosd.service\nis-failed --quiet flynnosd.service\n{back}"
            )
        );
        std::fs::remove_file(&log).unwrap();
    }
}

// ---- migrate ----

const OLD_FLYNNOSD: &str = r#"
time_zone = "America/Phoenix"
data_dir = "/var/lib/flynnos-test"

[log]
level = "debug"

[health]
listen = "127.0.0.1:7870"

[store]
sync = "manual"

[ssh]
source_address = "192.0.2.10"

[[device]]
id = "box"
plugin = "linux-host"

[device.ssh]
host = "box.example"
"#;

#[test]
fn migrate_builds_a_file_that_resolves_to_the_same_files() {
    let text = migrate::migrate_for(
        &Sources {
            flynnosd: Some(OLD_FLYNNOSD.into()),
        },
        Some("arcade"),
    )
    .unwrap();
    let c = Config::parse(&text).unwrap();
    c.check().unwrap();
    assert_eq!(c.machines(), ["arcade"]);
    let arcade = c.resolve("arcade").unwrap();
    let old: toml::Table = OLD_FLYNNOSD.parse().unwrap();
    assert_eq!(arcade.components[0].table, old);

    // and the first apply over the old files changes nothing
    let t = Tmp::new();
    let e = Env {
        restart: |_| Ok(()),
        master: t.path("flynnos.toml"),
        state_dir: t.path("state"),
        targets: Targets {
            flynnosd: t.path("flynnosd.toml"),
        },
        machine: "arcade".into(),
        author: "t".into(),
    };
    std::fs::write(&e.master, &text).unwrap();
    std::fs::write(&e.targets.flynnosd, OLD_FLYNNOSD).unwrap();
    let plan = apply::preview(&e).unwrap();
    assert!(plan.lines.is_empty(), "{}", plan.render());
    assert!(!plan.changed());
    let out = apply::apply(
        &e,
        &Opts {
            now: 1,
            ..Opts::default()
        },
    )
    .unwrap();
    assert_eq!(out.generation, Some(1));
    assert_eq!(Store::new(&e.state_dir).load(1).unwrap().kind, "adopt");
}

#[test]
fn migrate_one_source_has_no_machine_tables() {
    let text = migrate::migrate(&Sources {
        flynnosd: Some(OLD_FLYNNOSD.into()),
    })
    .unwrap();
    assert!(!text.contains("[machine"));
    assert!(text.contains("[service.log]"));
    assert!(migrate::migrate(&Sources::default()).is_err());
}

#[test]
fn migrate_refuses_what_it_cannot_place() {
    let e = migrate::migrate(&Sources {
        flynnosd: Some("bogus = 1".into()),
    })
    .unwrap_err();
    assert!(e.to_string().contains("bogus"), "{e}");
}

// ---- migrate: every table flynnosd reads ----

/// A synthetic flynnosd.toml with one of every table flynnosd's own parser
/// reads, shaped like a real box (two `[[target]]`, `[up]`, `[sextant]` with
/// `[sextant.ssh_keys]`, a remote client, a portal), with made-up values.
const ALL_TABLES: &str = r#"
data_dir = "/var/lib/flynnos-test"
time_zone = "America/Phoenix"

[log]
level = "info"
format = "json"

[health]
enabled = true
listen = "127.0.0.1:7870"

[store]
sync = "always"
recovery = "truncate"
verify_on_start = true

[remote]
listen = "127.0.0.1:8790"
public_url = "https://mcp.example"
grant_max_days = 30

[[remote.client]]
client_id = "https://client.example/id"
name = "Test client"
agent = "claude"
redirect_uris = ["https://client.example/cb"]
scopes = ["flynnos:read", "flynnos:write"]

[portal]
listen = "127.0.0.1:8791"
web_dir = "/srv/portal-test/current"
hosts = ["portal.example"]

[ssh]
source_address = "192.0.2.10"
allow_addresses = ["192.0.2.0/24"]

[ha_export]
enabled = false
host = "mqtt.example"
port = 1883

[ci_mqtt]
enabled = false
host = "mqtt.example"
port = 1883

[ha_read]
enabled = false
host = "ha.example"
port = 80
token_file = "/etc/flynnos-test/ha-read-token"

[[ha_read.tile]]
id = "power"
label = "Power"
entities = ["sensor.battery_percent", "sensor.solar_power"]

[ha_registry]
enabled = false
host = "ha.example"
port = 80
token_file = "/etc/flynnos-test/ha-registry-token"
places = true
every_min = 360

[kora]
enabled = false
listen = "127.0.0.1:7841"
retention_days = 30
lab_repo = "example-owner/kora-proving-ground"
lab_token_file = "/etc/flynnos-test/kora-lab-token"

[sextant]
gate = "warn"
stale_after_min = 240
goal = "synthetic goal"
principals = ["desk-a", "code"]
exempt_agents = ["hook"]
card_key = "sextant-card-key"
ssh_identity = "warn"
periscope_state = "/var/lib/periscope-test/state.json"

[sextant.ssh_keys]
code = "SHA256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
desk-a = "SHA256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"

[records]
quiet_min = 30
handoff_expire_h = 72
import_agents = ["copy"]

[records.rule_scopes]
desk-a = ["all", "pm"]

[custody]
origin = "log.example/disc"
checkpoint_every = 500

[notify]
ha_service = "notify.mobile_app_example_phone"
ha_event_entity = "event.example_flynnos_alert"

[up]
interval_s = 40

[[target]]
id = "nuc"
enabled = true

[[target]]
id = "nas"
host = "nas.example"
port = 445

[[device]]
id = "box"
plugin = "linux-host"

[device.ssh]
host = "box.example"

[memory]
trim = false
trim_every_s = 600
"#;

/// Every top-level key or table in `ALL_TABLES`.
const ALL_TOP: &[&str] = &[
    "data_dir",
    "time_zone",
    "log",
    "health",
    "store",
    "remote",
    "portal",
    "ssh",
    "ha_export",
    "ci_mqtt",
    "ha_read",
    "ha_registry",
    "kora",
    "sextant",
    "records",
    "custody",
    "memory",
    "notify",
    "up",
    "target",
    "device",
];

/// What the migrated file must show for each table (also the dry run).
const SHOWN: &[&str] = &[
    "[service.log]",
    "[service.memory]",
    "[service.health]",
    "[service.store]",
    "[service.remote]",
    "[[service.remote.client]]",
    "[service.portal]",
    "[service.ssh]",
    "[service.ha_export]",
    "[service.ci_mqtt]",
    "[service.ha_read]",
    "[[service.ha_read.tile]]",
    "[service.ha_registry]",
    "[service.kora]",
    "[service.sextant]",
    "[service.sextant.ssh_keys]",
    "[service.records]",
    "[service.custody]",
    "[service.notify]",
    "[service.up]",
    "[[service.target]]",
    "[[device]]",
];

#[test]
fn migrate_carries_every_table_and_round_trips() {
    // flynnosd itself accepts the file
    flynnosd::config::Config::parse(ALL_TABLES).unwrap();
    let text = migrate::migrate_for(
        &Sources {
            flynnosd: Some(ALL_TABLES.into()),
        },
        Some("arcade"),
    )
    .unwrap();
    for part in SHOWN {
        assert!(text.contains(part), "{part} missing from:\n{text}");
    }
    migrate::verify_round_trip(ALL_TABLES, &text, "arcade").unwrap();
    let c = Config::parse(&text).unwrap();
    c.check().unwrap();
    let old: toml::Table = ALL_TABLES.parse().unwrap();
    assert_eq!(c.resolve("arcade").unwrap().components[0].table, old);
    // and the first apply over the old file changes nothing
    let t = Tmp::new();
    let e = Env {
        restart: |_| Ok(()),
        master: t.path("flynnos.toml"),
        state_dir: t.path("state"),
        targets: Targets {
            flynnosd: t.path("flynnosd.toml"),
        },
        machine: "arcade".into(),
        author: "t".into(),
    };
    std::fs::write(&e.master, &text).unwrap();
    std::fs::write(&e.targets.flynnosd, ALL_TABLES).unwrap();
    let plan = apply::preview(&e).unwrap();
    assert!(plan.lines.is_empty(), "{}", plan.render());
}

#[test]
fn migrate_covers_every_top_level_key_flynnosd_reads() {
    // Fails when flynnosd's parser starts reading a top-level key or table
    // that ALL_TABLES (and so this crate's tests) does not yet cover: add it
    // to the fixture and check migrate carries it.
    let src = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../flynnosd/src/config.rs"
    ));
    let start = src.find("pub fn parse(text: &str)").expect("parse fn");
    let end = src[start..].find("pub fn load(").expect("load fn") + start;
    let mut read: Vec<String> = Vec::new();
    for line in src[start..end].lines() {
        for pat in ["&mut root, \"", "root.remove(\"", "root.contains_key(\""] {
            if let Some(i) = line.find(pat) {
                let rest = &line[i + pat.len()..];
                if let Some(n) = rest.split('"').next().filter(|n| !n.is_empty()) {
                    read.push(n.to_string());
                }
            }
        }
    }
    assert!(read.len() >= 10, "the scan found too little: {read:?}");
    for k in &read {
        assert!(
            ALL_TOP.contains(&k.as_str()),
            "flynnosd reads `{k}` but the migrate fixture does not cover it"
        );
    }
    // the fixture really holds every one of ALL_TOP
    let old: toml::Table = ALL_TABLES.parse().unwrap();
    for k in ALL_TOP {
        assert!(old.contains_key(*k), "ALL_TABLES lacks {k}");
    }
    // and a key flynnosd does not read is still refused, by flynnosd's parser
    let e = migrate::migrate(&Sources {
        flynnosd: Some(format!("{ALL_TABLES}\n[no_such_table]\nx = 1\n")),
    })
    .unwrap_err();
    assert!(e.to_string().contains("no_such_table"), "{e}");
}

#[test]
fn service_tables_never_print_a_secret_looking_value() {
    let secret = "sk-test-0123456789abcdef0123456789abcdef";
    let e = err(&format!(
        "schema = 1\n[service.sextant]\ngoal = \"{secret}\"\n"
    ));
    assert!(e.contains("secret"), "{e}");
    assert!(!e.contains(secret), "{e}");
    let e = err(&format!(
        "schema = 1\n[[service.target]]\nid = \"x\"\ntoken = \"{secret}\"\n"
    ));
    assert!(e.contains("secret") && !e.contains(secret), "{e}");
}

#[test]
fn cli_migrate_dry_run_lists_every_table() {
    let t = Tmp::new();
    let live = t.path("live.toml");
    std::fs::write(&live, ALL_TABLES).unwrap();
    let o = flynnos(
        &t,
        &[
            "config",
            "migrate",
            "--dry-run",
            "--flynnosd",
            live.to_str().unwrap(),
        ],
    );
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        o.status.success(),
        "{} {out}",
        String::from_utf8_lossy(&o.stderr)
    );
    for part in SHOWN {
        assert!(out.contains(part), "{part} missing from:\n{out}");
    }
    assert!(out.contains("round trip checked"), "{out}");
    assert!(!t.path("flynnos.toml").exists());
}

// ---- the binary ----

fn flynnos(t: &Tmp, args: &[&str]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_flynnos"))
        .args(args)
        .arg("--config")
        .arg(t.path("flynnos.toml"))
        .arg("--state-dir")
        .arg(t.path("state"))
        .arg("--flynnosd-target")
        .arg(t.path("out/flynnosd.toml"))
        .arg("--machine")
        .arg("arcade")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap()
}

/// `--help` answered "unknown flag --help" (FT-2009).
#[test]
fn asking_for_help_prints_it_and_runs_nothing() {
    let t = Tmp::new();
    std::fs::write(t.path("flynnos.toml"), BASE).unwrap();
    let help = flynnos(&t, &["help"]);
    for args in [
        &["--help"][..],
        &["-h"],
        &["apply", "--help"],
        &["apply", "-h"],
    ] {
        let o = flynnos(&t, args);
        let said = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success(), "{args:?}: {said}");
        assert_eq!(o.stdout, help.stdout, "{args:?}");
    }
    assert!(!t.path("out/flynnosd.toml").exists());
}

#[test]
fn cli_end_to_end() {
    let t = Tmp::new();
    std::fs::write(t.path("flynnos.toml"), BASE).unwrap();
    let o = flynnos(&t, &["check"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let o = flynnos(&t, &["apply", "--dry-run"]);
    assert!(o.status.success());
    assert!(String::from_utf8_lossy(&o.stdout).contains("NEEDS-YES"));
    assert!(!t.path("out/flynnosd.toml").exists());
    // no terminal and no --yes: refuses, changes nothing
    let o = flynnos(&t, &["apply"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(!t.path("out/flynnosd.toml").exists());
    let o = flynnos(&t, &["apply", "--yes", "--why", "first"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(t.path("out/flynnosd.toml").exists());
    let o = flynnos(&t, &["gen", "list"]);
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(out.contains("first") && out.contains("(current)"), "{out}");
    let o = flynnos(&t, &["show"]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("flynnosd.toml"));
    let o = flynnos(&t, &["rollback", "7", "--yes"]);
    assert_eq!(o.status.code(), Some(1));
    let o = flynnos(&t, &["bogus"]);
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn cli_try_reverts_by_itself() {
    let t = Tmp::new();
    std::fs::write(t.path("flynnos.toml"), BASE).unwrap();
    assert!(flynnos(&t, &["apply", "--yes"]).status.success());
    std::fs::write(
        t.path("flynnos.toml"),
        BASE.replace("\"info\"", "\"debug\""),
    )
    .unwrap();
    let o = flynnos(&t, &["apply", "--yes", "--try", "2"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(read(&t.path("out/flynnosd.toml")).contains("debug"));
    // the detached watcher goes back after the deadline
    let mut back = false;
    for _ in 0..80 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        if read(&t.path("out/flynnosd.toml")).contains("info") {
            back = true;
            break;
        }
    }
    assert!(back, "the watcher did not revert");
}

// ---- review round: safety of the writes ----

use flynnos_config::plan::{self, impact};
use flynnos_config::store::{self, LockError};
use std::os::unix::fs::{MetadataExt, PermissionsExt};

fn is_root() -> bool {
    std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0)
}

#[test]
fn a_symlinked_target_is_refused_and_left_alone() {
    let (t, e) = setup("arcade", BASE);
    std::fs::create_dir_all(t.path("etc")).unwrap();
    let victim = t.path("victim");
    std::fs::write(&victim, "precious").unwrap();
    std::os::unix::fs::symlink(&victim, &e.targets.flynnosd).unwrap();
    let err = apply::apply(&e, &opts(1)).unwrap_err().to_string();
    assert!(err.contains("symlink"), "{err}");
    assert_eq!(read(&victim), "precious");
    assert!(Store::new(&e.state_dir).list().is_empty());
}

#[test]
fn write_atomic_never_follows_a_planted_name_or_link() {
    let t = Tmp::new();
    let target = t.path("x.toml");
    // a link planted where a predictable temp name used to be
    let victim = t.path("victim");
    std::fs::write(&victim, "precious").unwrap();
    for n in [std::process::id().to_string(), "tmp".into()] {
        let _ = std::os::unix::fs::symlink(&victim, t.path(&format!(".x.toml.flynnos-tmp-{n}")));
    }
    store::write_atomic(&target, b"new", 0o600).unwrap();
    assert_eq!(read(&victim), "precious");
    assert_eq!(read(&target), "new");
    let err = store::write_atomic(&t.0, b"x", 0o600).unwrap_err();
    assert!(err.contains("not a regular file"), "{err}");
}

#[test]
fn modes_are_kept_and_new_files_are_private_where_they_should_be() {
    let (t, e) = setup("base", "schema = 1\n[home]\ntime_zone = \"UTC\"\n");
    std::fs::create_dir_all(t.path("etc")).unwrap();
    std::fs::write(&e.targets.flynnosd, "time_zone = \"America/Phoenix\"\n").unwrap();
    std::fs::set_permissions(&e.targets.flynnosd, std::fs::Permissions::from_mode(0o640)).unwrap();
    if is_root() {
        std::os::unix::fs::chown(&e.targets.flynnosd, Some(0), Some(4242)).unwrap();
    }
    apply::apply(&e, &opts(1)).unwrap();
    let m = std::fs::metadata(&e.targets.flynnosd).unwrap();
    assert_eq!(
        m.permissions().mode() & 0o7777,
        0o640,
        "an existing file keeps its mode"
    );
    if is_root() {
        assert_eq!((m.uid(), m.gid()), (0, 4242), "and its owner and group");
    }
    let s = std::fs::metadata(e.state_dir.join("generations/0001/meta.toml")).unwrap();
    assert_eq!(s.permissions().mode() & 0o7777, 0o600);
}

#[test]
fn a_rollback_writes_the_master_copy_private() {
    let (_t, e) = setup("arcade", BASE);
    apply::apply(&e, &opts(1)).unwrap();
    std::fs::write(&e.master, BASE.replace("\"info\"", "\"warn\"")).unwrap();
    apply::apply(&e, &opts(2)).unwrap();
    let out = apply::rollback(&e, Some(1), &opts(3)).unwrap();
    let mine: Vec<_> = out
        .saved
        .iter()
        .filter(|p| p.starts_with(&e.state_dir))
        .collect();
    assert!(!mine.is_empty());
    for p in mine {
        assert_eq!(
            std::fs::metadata(p).unwrap().permissions().mode() & 0o7777,
            0o600
        );
    }
}

#[test]
fn a_target_that_cannot_be_read_stops_the_plan() {
    let (t, e) = setup("arcade", BASE);
    std::fs::create_dir_all(&e.targets.flynnosd).unwrap(); // a directory where the file goes
    let _ = t;
    assert!(apply::preview(&e).is_err());
}

#[test]
fn the_plan_hash_moves_when_the_disk_moves() {
    let (_t, e) = setup("arcade", BASE);
    apply::apply(&e, &opts(1)).unwrap();
    std::fs::write(&e.master, BASE.replace("\"info\"", "\"warn\"")).unwrap();
    let h1 = apply::preview(&e).unwrap().hash;
    let mut t = read(&e.targets.flynnosd);
    t.push_str("# someone touched it\n");
    std::fs::write(&e.targets.flynnosd, t).unwrap();
    assert_ne!(apply::preview(&e).unwrap().hash, h1);
}

#[test]
fn a_hand_edit_is_kept_when_it_is_replaced() {
    let (_t, e) = setup("arcade", BASE);
    apply::apply(&e, &opts(1)).unwrap();
    let mut t = read(&e.targets.flynnosd);
    t.push_str("\n[store]\nsync = \"manual\"\n");
    std::fs::write(&e.targets.flynnosd, &t).unwrap();
    let out = apply::apply(&e, &opts(2)).unwrap();
    // the state dir's copy of the hand edit, and the .prev beside the file
    assert_eq!(out.saved.len(), 2);
    assert_eq!(read(&out.saved[0]), t);
    assert_eq!(read(&out.saved[1]), t);
}

// ---- locks and the deadman ----

#[test]
fn the_lock_is_an_flock_so_a_dead_holder_never_blocks() {
    let t = Tmp::new();
    let s = Store::new(&t.path("state"));
    let a = s.lock().unwrap();
    assert_eq!(s.lock().unwrap_err(), LockError::Busy);
    drop(a);
    s.lock().unwrap();
    // a leftover lock file with nobody holding it is not a lock
    assert!(t.path("state/apply.lock").exists());
    s.lock().unwrap();
}

#[test]
fn a_busy_lock_means_try_again_not_failure() {
    let (_t, e) = two_generations();
    let mut o = opts(200);
    o.try_secs = Some(10);
    apply::apply(&e, &o).unwrap();
    let held = Store::new(&e.state_dir).lock().unwrap();
    assert_eq!(apply::revert_due(&e, 9999).unwrap_err(), Error::Busy);
    drop(held);
    assert_eq!(apply::revert_due(&e, 9999).unwrap(), Some(3));
}

#[test]
fn a_stale_watcher_never_acts_on_an_older_try() {
    let (_t, e) = two_generations();
    let mut o = opts(200);
    o.try_secs = Some(100);
    apply::apply(&e, &o).unwrap(); // gen 2, deadline 300
    apply::keep(&e, 250).unwrap();
    std::fs::write(&e.master, read(&e.master).replace("\"debug\"", "\"warn\"")).unwrap();
    let mut o = opts(260);
    o.try_secs = Some(1000);
    apply::apply(&e, &o).unwrap(); // gen 3, deadline 1260, back to 2
    // the first try's watcher wakes at 300: the marker it sees is the new one, not due
    assert_eq!(apply::revert_due(&e, 300).unwrap(), None);
    assert!(Store::new(&e.state_dir).pending().is_some());
    assert_eq!(apply::revert_due(&e, 1260).unwrap(), Some(4));
    let g = Store::new(&e.state_dir).load(4).unwrap();
    assert_eq!(
        g.rollback_of,
        Some(2),
        "back to the generation before the newer try"
    );
    assert!(read(&e.targets.flynnosd).contains("debug"));
}

#[test]
fn the_deadman_is_written_before_the_files_and_dropped_on_failure() {
    // a failing apply with --try leaves no pending marker
    let (t3, e3) = setup("base", "schema = 1\n[home]\ntime_zone = \"UTC\"\n");
    apply::apply(&e3, &opts(1)).unwrap();
    std::fs::write(
        &e3.master,
        "schema = 1\n[home]\ntime_zone = \"Europe/Paris\"\n",
    )
    .unwrap();
    // the target is a link now, which is never written through: the write fails
    let real = t3.path("real.toml");
    std::fs::rename(&e3.targets.flynnosd, &real).unwrap();
    std::os::unix::fs::symlink(&real, &e3.targets.flynnosd).unwrap();
    let mut o = opts(10);
    o.try_secs = Some(60);
    assert!(apply::apply(&e3, &o).is_err());
    assert!(Store::new(&e3.state_dir).pending().is_none());
    assert!(
        read(&e3.targets.flynnosd).contains("America/Phoenix")
            || read(&e3.targets.flynnosd).contains("UTC")
    );
}

/// Generation 2 as main recorded it before the Mac app was removed: a
/// `portal.toml` beside `flynnosd.toml`, from a master that still has the
/// app's section. A new `--try` (generation 3) is then waiting on top of it.
fn a_try_over_an_old_two_file_generation() -> (Tmp, Env, String) {
    let (t, e) = setup("arcade", BASE);
    apply::apply(&e, &opts(100)).unwrap();
    let s = Store::new(&e.state_dir);
    let mut old = s.load(1).unwrap();
    old.number = 2;
    old.parent = Some(1);
    old.master = format!("{BASE}\n[connectors.arcade]\nhost = \"a\"\n");
    old.files.push((
        "portal".into(),
        "[connectors.arcade]\nhost = \"a\"\n".into(),
    ));
    s.record(&old).unwrap();
    std::fs::write(&e.master, BASE.replace("\"info\"", "\"debug\"")).unwrap();
    let mut o = opts(200);
    o.try_secs = Some(100);
    assert_eq!(apply::apply(&e, &o).unwrap().generation, Some(3));
    assert!(read(&e.targets.flynnosd).contains("debug"));
    (t, e, old.master)
}

#[test]
fn a_try_reverts_onto_an_old_generation_that_has_a_portal_file() {
    for by_hand in [false, true] {
        let (t, e, old_master) = a_try_over_an_old_two_file_generation();
        let reverted = if by_hand {
            apply::revert_now(&e, 210)
        } else {
            apply::revert_due(&e, 300)
        };
        assert_eq!(reverted.unwrap(), Some(4), "by hand: {by_hand}");
        let s = Store::new(&e.state_dir);
        assert!(s.pending().is_none(), "nothing blocks the next apply");
        assert!(read(&e.targets.flynnosd).contains("info"));
        assert_eq!(read(&e.master), old_master);
        assert!(!t.path("portal.toml").exists() && !t.path("etc/portal.toml").exists());
        let names: Vec<String> = s.load(4).unwrap().files.into_iter().map(|f| f.0).collect();
        assert_eq!(names, ["flynnosd"]);
    }
}

#[test]
fn a_generation_with_an_unknown_file_is_still_refused() {
    let (_t, e) = setup("arcade", BASE);
    apply::apply(&e, &opts(1)).unwrap();
    let s = Store::new(&e.state_dir);
    let mut odd = s.load(1).unwrap();
    odd.number = 2;
    odd.files.push(("toaster".into(), "x = 1\n".into()));
    s.record(&odd).unwrap();
    let err = apply::rollback(&e, Some(2), &opts(2)).unwrap_err();
    assert!(err.to_string().contains("unknown file toaster"), "{err}");
}

#[test]
fn revert_now_aborts_a_try_and_keeps_a_copy() {
    let (_t, e) = two_generations();
    let mut o = opts(200);
    o.try_secs = Some(600);
    apply::apply(&e, &o).unwrap();
    assert!(read(&e.targets.flynnosd).contains("debug"));
    assert_eq!(apply::revert_now(&e, 210).unwrap(), Some(3));
    assert!(read(&e.targets.flynnosd).contains("info"));
    assert!(Store::new(&e.state_dir).pending().is_none());
    assert_eq!(apply::revert_now(&e, 211).unwrap(), None);
    assert!(
        Store::new(&e.state_dir)
            .load(3)
            .unwrap()
            .why
            .contains("revert-now")
    );
    // the debug master that the revert replaced was saved
    assert!(
        std::fs::read_dir(e.state_dir.join("saved"))
            .unwrap()
            .count()
            >= 1
    );
}

// ---- who has to say yes: one table ----

#[test]
fn the_yes_table_says_what_flynn_decided() {
    for k in [
        "data_dir",
        "store.recovery",
        "store.sync",
        "remote.listen",
        "remote.client[c].scopes",
        "device[ha].native.credential",
    ] {
        assert_eq!(impact("flynnosd", k), Impact::NeedsYes, "{k}");
    }
    for k in [
        "log.level",
        "time_zone",
        "health.listen",
        "ssh.source_address",
        "device[a]",
        "device[a].ssh.host",
        "device[a].native.url",
    ] {
        assert_eq!(impact("flynnosd", k), Impact::Restart, "{k}");
    }
    assert!(plan::RULES.iter().all(|(c, _, _)| *c == "flynnosd"));
}

#[test]
fn a_device_coming_and_going_is_not_a_yes_but_its_credential_is() {
    let (_t, e) = setup("arcade", "schema = 1\n[home]\ntime_zone = \"UTC\"\n");
    apply::apply(&e, &opts(1)).unwrap();
    let with_dev = "schema = 1\n[home]\ntime_zone = \"UTC\"\n[[device]]\nid = \"box\"\nplugin = \"linux-host\"\n[device.ssh]\nhost = \"box.example\"\n";
    std::fs::write(&e.master, with_dev).unwrap();
    let plan = apply::preview(&e).unwrap();
    assert!(
        !plan.lines.is_empty() && !plan.needs_yes(),
        "{}",
        plan.render()
    );
    let with_cred = with_dev.replace("[device.ssh]", "[device.native]\nurl = \"http://box.example:8123\"\ncredential = \"box.token\"\n[device.ssh]");
    std::fs::write(&e.master, with_cred).unwrap();
    assert!(apply::preview(&e).unwrap().needs_yes());
}

// ---- secrets ----

#[test]
fn more_ways_to_write_a_secret_are_caught() {
    for bad in [
        "[service.example]\npassword = 12345678",
        "[service.example]\ntoken = [\"a\", \"b\"]",
        "[service.example]\nhost = \"https://user:hunter2@example.com/x\"",
        "[service.example]\nhost = \"dGhpcy9pcy9hL2xvbmcvYmFzZTY0L3NlY3JldC92YWx1ZTEyMw==\"",
        "[service.example]\npsk = \"x\"",
        "[service.example]\nauth = \"x\"",
        "[service.example]\nbearer = \"x\"",
        "[service.example]\ncookie = \"x\"",
        "[service.example]\npwd = \"x\"",
        "[service.example]\npass = \"x\"",
        "[service.example]\nssh_key = \"x\"",
        "[service.example.nested]\nclient-secret = 5",
    ] {
        let e = err(&format!("schema = 1\n{bad}"));
        assert!(e.contains("secret"), "{bad}: {e}");
    }
    for ok in [
        "[service.example]\ntoken_file = \"/etc/flynnos/token\"",
        "[service.example]\nkey_ref = \"ha.admin\"",
        "[service.example]\nsecret_name = \"ha.admin\"",
        "[service.example]\nhost = \"123e4567-e89b-12d3-a456-426614174000\"",
        "[service.example]\nhost = \"a-very-long-host-name-for-the-box.home.example\"",
        "[service.example]\nhost = \"/var/lib/flynnos2/some/long/path/with/digits/123\"",
        "[service.example]\nhost = \"flynnos@arcade.example\"",
        "[service.example]\nkeys = []",
    ] {
        Config::parse(&format!("schema = 1\n{ok}")).unwrap_or_else(|e| panic!("{ok}: {e}"));
    }
}

// ---- dry start ----

#[test]
fn a_config_the_service_would_refuse_is_refused_here() {
    let e = err(
        "schema = 1\n[[device]]\nid = \"a\"\nplugin = \"no-such-plugin\"\n[device.native]\nurl = \"http://a.example\"",
    );
    assert!(e.contains("would not start"), "{e}");
}

#[test]
fn a_leftover_copy_section_is_noted_and_changes_nothing() {
    // the nightly copy is gone (FT-1784); a file written for it must still work,
    // keys this build never heard of included
    let plain =
        "schema = 1\n[service.log]\nlevel = \"info\"\n[machine.arcade]\nruns = [\"flynnosd\"]\n";
    let left = format!(
        "{plain}[machine.arcade.copy]\non_hand_edit = \"stop\"\n[copy]\nmode = \"write\"\npush_retries = 3\ndeploy_key_path = \"/var/lib/example/keys/repo\"\nswitch_marker = \"m:120\"\nnope = 1\n"
    );
    let (plain, left) = (Config::parse(plain).unwrap(), Config::parse(&left).unwrap());
    left.check().unwrap();
    assert_eq!(
        left.resolve("arcade").unwrap(),
        plain.resolve("arcade").unwrap()
    );
    assert!(plain.notes().is_empty());
    let notes = left.notes();
    assert_eq!(notes.len(), 2, "{notes:?}");
    for (n, at) in notes.iter().zip(["[copy]", "[machine.arcade.copy]"]) {
        assert!(
            n.starts_with(&format!("{at} is no longer used, you can delete it")),
            "{n}"
        );
    }
    // only the section itself: `copy` is still unknown inside another one
    assert!(err("schema = 1\n[home]\ncopy = 1").contains("unknown key"));
}

#[test]
fn check_and_apply_go_on_with_a_leftover_copy_section_and_say_so() {
    let t = Tmp::new();
    let file = t.path("flynnos.toml");
    std::fs::write(&file, "schema = 1\n[copy]\nmode = \"write\"\n").unwrap();
    for cmd in [&["check"][..], &["apply", "--dry-run"]] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_flynnos"))
            .args(cmd)
            .arg("--config")
            .arg(&file)
            .arg("--state-dir")
            .arg(t.path("state"))
            .arg("--flynnosd-target")
            .arg(t.path("flynnosd.toml"))
            .args(["--machine", "arcade"])
            .env("USER", "tester")
            .output()
            .unwrap();
        let said = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "{cmd:?}: {said}");
        assert!(
            said.contains("[copy] is no longer used, you can delete it"),
            "{cmd:?}: {said}"
        );
    }
}

#[test]
fn the_plugin_section_is_checked_by_the_code_that_reads_it() {
    let ok = "schema = 1\n[plugin]\nplugin_connector_url = \"https://mcp.example.test\"\n[machine.arcade]\nruns = [\"flynnosd\"]\n[machine.arcade.plugin]\nplugin_connector_url = \"\"";
    let c = Config::parse(ok).unwrap();
    c.check().unwrap();
    // nothing is generated from it
    let r = c.resolve("arcade").unwrap();
    assert!(r.components.iter().all(|x| !x.text.contains("plugin")));
    let e = err("schema = 1\n[plugin]\nnope = 1");
    assert!(e.contains("plugin.nope"), "{e}");
    let e = err("schema = 1\n[machine.arcade.plugin]\nplugin_connector_url = \"http://x.example\"");
    assert!(
        e.contains("machine.arcade.plugin.plugin_connector_url"),
        "{e}"
    );
}
