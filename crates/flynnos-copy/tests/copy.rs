//! The nightly copy against an in-process server (`Core` over a `MemStore`)
//! and a local bare repo (no network): verify, write, hand edits, a push
//! race, the lock, symlinks, odd names and credentials. Synthetic text only.

use disc_store_file::MemStore;
use flynnos_copy::config::{CopyConfig, Mode, OnHandEdit};
use flynnos_copy::convert::Zone;
use flynnos_copy::copy::{self, CopyError, Opts, Outcome, Status};
use flynnos_copy::door::{Door, DoorError, Reply};
use flynnos_copy::git::{AUTHOR_EMAIL, AUTHOR_NAME, Git, refused_arg, ssh_command};
use flynnos_copy::import::{self, Opts as ImportOpts};
use flynnos_copy::source::load;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::blobs::Uploads;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const NOW: u64 = 1_796_472_000;
const COMP: &str = "docs/components/irrigation.md";
const LOG: &str = "docs/log/2026-01-05.md";

struct Server {
    core: Core<MemStore>,
    dir: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fcopyw-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn server(tag: &str) -> Server {
    let dir = tmp(tag);
    std::fs::create_dir_all(dir.join("root")).unwrap();
    let zone = HomeZone::default();
    let plugins = flynnos_mcp::default_plugins(&zone).unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        plugins,
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_472_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_uploads(
        Uploads::new(
            dir.join("blobs"),
            &[dir.join("root")],
            None,
            flynnos_mcp::blobs::DEFAULT_QUOTA,
        )
        .unwrap(),
    );
    Server { core, dir }
}

fn who(name: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: name.into(),
            session: format!("{name}-s"),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: None,
    }
}

struct CoreDoor<'a>(&'a Core<MemStore>, &'static str);

impl Door for CoreDoor<'_> {
    fn call(&mut self, tool: &str, args: Value) -> Result<Reply, DoorError> {
        let r = self.0.call(tool, args.as_object().cloned(), &who(self.1));
        Ok(Reply {
            body: r.structured_content.clone().unwrap_or(Value::Null),
            is_error: r.is_error == Some(true),
        })
    }

    fn read_blob(&mut self, hex: &str) -> Result<Vec<u8>, DoorError> {
        self.0
            .read_blob(&format!("flynn://blob/sha256:{hex}"), &who(self.1))
            .map(|(_, b)| b)
            .map_err(|_| DoorError::Protocol("blob read refused"))
    }
}

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../flynnos-mirror/tests/fixtures/repo")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &t);
        } else {
            std::fs::copy(e.path(), &t).unwrap();
        }
    }
}

/// Run git for test setup (not the code under test).
fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Seed Bot")
        .env("GIT_AUTHOR_EMAIL", "seed@example.invalid")
        .env("GIT_COMMITTER_NAME", "Seed Bot")
        .env("GIT_COMMITTER_EMAIL", "seed@example.invalid")
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?} failed");
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// A bare repo holding the fixture (after `mutate`) on `main`.
fn seed(base: &Path, mutate: impl FnOnce(&Path)) -> PathBuf {
    let work = base.join("seed");
    copy_dir(&fixture(), &work);
    mutate(&work);
    git(&work, &["init", "-q", "-b", "main"]);
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "seed"]);
    let bare = base.join("origin.git");
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "-q", "--bare", "-b", "main"]);
    git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&work, &["push", "-q", "origin", "main"]);
    bare
}

fn bare_show(bare: &Path, path: &str) -> String {
    git(bare, &["show", &format!("main:{path}")])
}

/// Another clone changes `path` and pushes (a hand edit, or a race).
fn hand_edit(base: &Path, bare: &Path, path: &str, text: &str, n: u32) {
    let c = base.join(format!("other-{n}"));
    git(
        base,
        &["clone", "-q", bare.to_str().unwrap(), c.to_str().unwrap()],
    );
    std::fs::write(c.join(path), text).unwrap();
    git(&c, &["add", "-A"]);
    git(&c, &["commit", "-q", "-m", "by hand"]);
    git(&c, &["push", "-q", "origin", "main"]);
}

/// Import the fixture into the server (the chain the copy reads).
fn import_chain(s: &Server, base: &Path, extra_words: Option<(&str, &str)>) {
    let design = base.join("design");
    copy_dir(&fixture(), &design);
    if let Some((name, text)) = extra_words {
        std::fs::write(design.join("docs/source").join(name), text).unwrap();
    }
    let public = base.join("public");
    std::fs::create_dir_all(public.join("docs")).unwrap();
    std::fs::copy(
        design.join("docs/decisions-flynnos.md"),
        public.join("docs/decisions.md"),
    )
    .unwrap();
    let src = load(&design, Some(&public)).unwrap();
    let o = ImportOpts {
        dry_run: false,
        zone: Zone::default(),
        date: "2026-01-06".into(),
        state_path: Some(base.join("import-state.json")),
    };
    import::run(&mut CoreDoor(&s.core, "importer"), &src, &o).unwrap();
}

/// Replace an imported article's body (as the importer's own agent).
fn set_body(s: &Server, path: &str, body: &str) {
    let key = format!("ea:{path}");
    let r = s.core.call(
        "find",
        json!({"queries":[{"kinds":["article"],"state":"any","fields":["import_key"],
            "filter":{"import_key": key}}]})
        .as_object()
        .cloned(),
        &who("importer"),
    );
    let row = r.structured_content.unwrap()["results"][0]["rows"][0].clone();
    let p = s.core.call(
        "plan",
        json!({"ops":[{"op":"update","id":row["id"],"expected_version":row["v"],
            "set":{"body": body}}]})
        .as_object()
        .cloned(),
        &who("importer"),
    );
    assert_ne!(p.is_error, Some(true), "{:?}", p.structured_content);
    let id = p.structured_content.unwrap()["plan_id"].clone();
    let a = s.core.call(
        "apply",
        json!({"plan_id": id, "idempotency_key": format!("k-body-{}", &body.len())})
            .as_object()
            .cloned(),
        &who("importer"),
    );
    assert_ne!(a.is_error, Some(true), "{:?}", a.structured_content);
}

fn cfg(base: &Path, bare: &Path, mode: Mode) -> CopyConfig {
    CopyConfig {
        mode,
        repo_dir: base.join("work"),
        remote: bare.to_str().unwrap().into(),
        state_dir: base.join("state"),
        ..CopyConfig::default()
    }
}

fn opts() -> Opts {
    Opts {
        zone: Zone::default(),
        date: "2026-01-06".into(),
        report_dir: None,
        against: None,
    }
}

fn run_copy(s: &Server, c: &CopyConfig, g: &mut Git) -> Result<Outcome, CopyError> {
    let lock = copy::acquire(c)?;
    copy::run(&mut CoreDoor(&s.core, "copy"), c, &opts(), g, &lock)
}

fn new_git(c: &CopyConfig) -> Git {
    Git::new("git", &c.repo_dir, None, NOW)
}

#[test]
fn verify_passes_on_a_repo_the_chain_was_imported_from() {
    let s = server("v1");
    let base = tmp("v1-b");
    import_chain(&s, &base, None);
    let bare = seed(&base, |_| {});
    let c = cfg(&base, &bare, Mode::Verify);
    let o = run_copy(&s, &c, &mut new_git(&c)).unwrap();
    assert_eq!(o.status, Status::Ok, "{:?}\n{}", o.counts, o.report);
    assert!(!o.pushed);
    assert_eq!(o.counts.get("content"), None, "{}", o.report);
    assert_eq!(o.counts["decision_records"], 6);
    assert_eq!(o.counts["decisions_in_repo"], 6);
    assert_eq!(o.counts["legacy_decision_records"], 12);
    assert!(o.counts["paths"] >= 12);
    // counts only on stdout
    let out = o.summary_json().to_string();
    assert!(!out.to_lowercase().contains("valve"), "{out}");
    // the verify wrote a baseline and changed nothing on the remote
    assert!(base.join("state/copy-state.json").exists());
    assert_eq!(git(&bare, &["rev-list", "--count", "main"]).trim(), "1");
    // a content difference is caught, and nothing is pushed
    let bad = base.join("work").join(COMP);
    std::fs::write(&bad, "x").unwrap(); // local junk only: the next run resets it
    hand_edit(
        &base,
        &bare,
        COMP,
        "# Irrigation component (synthetic sample)\n\nEdited.\n",
        1,
    );
    let o = run_copy(&s, &c, &mut new_git(&c)).unwrap();
    assert_eq!(o.status, Status::ContentDiff);
    assert_eq!(o.counts["content"], 1);
    assert!(o.report.contains("```diff"));
    assert_eq!(git(&bare, &["rev-list", "--count", "main"]).trim(), "2");
}

#[test]
fn a_changed_record_is_written_committed_as_the_owner_and_pushed() {
    let s = server("w1");
    let base = tmp("w1-b");
    import_chain(&s, &base, None);
    let bare = seed(&base, |_| {});
    let mut c = cfg(&base, &bare, Mode::Verify);
    assert_eq!(
        run_copy(&s, &c, &mut new_git(&c)).unwrap().status,
        Status::Ok
    );
    let new = "# Irrigation component (synthetic sample)\n\nChanged in the chain.\n";
    set_body(&s, COMP, new);
    c.mode = Mode::Write;
    let mut g = new_git(&c);
    let o = run_copy(&s, &c, &mut g).unwrap();
    assert_eq!(o.status, Status::Ok, "{:?}", o.counts);
    assert!(o.pushed);
    assert_eq!(o.counts["written"], 1);
    assert_eq!(bare_show(&bare, COMP), new);
    // the commit: owner identity, UTC, trailer
    let f = git(
        &bare,
        &[
            "log",
            "-1",
            "--date=raw",
            "--format=%an|%ae|%cn|%ce|%ad|%cd",
            "main",
        ],
    );
    let want = format!("{AUTHOR_NAME}|{AUTHOR_EMAIL}|{AUTHOR_NAME}|{AUTHOR_EMAIL}|");
    assert!(f.starts_with(&want), "{f}");
    assert!(
        f.trim().ends_with(&format!("{NOW} +0000|{NOW} +0000")),
        "{f}"
    );
    let msg = git(&bare, &["log", "-1", "--format=%B", "main"]);
    assert!(msg.starts_with("nightly copy: m:"), "{msg}");
    assert!(
        msg.trim_end()
            .ends_with("Co-Authored-By: Claude <noreply@anthropic.com>")
    );
    // only the owned file changed
    let files = git(&bare, &["show", "--name-only", "--format=", "main"]);
    assert_eq!(files.trim(), COMP);
    // the git arguments never carry a force flag; the push is a plain one
    for argv in &g.log {
        assert!(
            argv.iter()
                .all(|a| !a.starts_with("--force") && a != "-f" && !a.starts_with('+')),
            "{argv:?}"
        );
        assert!(argv.iter().all(|a| refused_arg(a).is_none()), "{argv:?}");
    }
    let pushes: Vec<_> = g.log.iter().filter(|a| a[0] == "push").collect();
    assert_eq!(pushes.len(), 1);
    assert_eq!(
        pushes[0],
        &[
            "push",
            "--porcelain",
            "--",
            "origin",
            "HEAD:refs/heads/main"
        ]
    );
    // a second run has nothing to do
    let o = run_copy(&s, &c, &mut new_git(&c)).unwrap();
    assert_eq!((o.status, o.pushed), (Status::Ok, false));
    assert_eq!(git(&bare, &["rev-list", "--count", "main"]).trim(), "2");
}

#[test]
fn a_hand_edited_path_is_skipped_and_the_others_are_written() {
    let s = server("h1");
    let base = tmp("h1-b");
    import_chain(&s, &base, None);
    let bare = seed(&base, |_| {});
    let mut c = cfg(&base, &bare, Mode::Verify);
    assert_eq!(
        run_copy(&s, &c, &mut new_git(&c)).unwrap().status,
        Status::Ok
    );
    let comp = "# Irrigation component (synthetic sample)\n\nChain edit.\n";
    set_body(&s, COMP, comp);
    set_body(
        &s,
        LOG,
        "# Log 2026-01-05 (synthetic sample)\n\nChain log edit.\n",
    );
    let hand = "# Log 2026-01-05 (synthetic sample)\n\nHand edit.\n";
    hand_edit(&base, &bare, LOG, hand, 1);
    c.mode = Mode::Write;
    let o = run_copy(&s, &c, &mut new_git(&c)).unwrap();
    assert_eq!(o.status, Status::HandEdit);
    assert_eq!(o.status.exit_code(), 4);
    assert_eq!((o.counts["hand_edits"], o.counts["written"]), (1, 1));
    assert!(o.pushed);
    assert_eq!(bare_show(&bare, COMP), comp);
    assert_eq!(bare_show(&bare, LOG), hand);
    // still left alone the next night, and in stop mode nothing is written
    let comp2 = "# Irrigation component (synthetic sample)\n\nChain edit two.\n";
    set_body(&s, COMP, comp2);
    c.on_hand_edit = OnHandEdit::Stop;
    let o = run_copy(&s, &c, &mut new_git(&c)).unwrap();
    assert_eq!(o.status, Status::HandEdit);
    assert_eq!((o.counts["written"], o.pushed), (0, false));
    assert_eq!(bare_show(&bare, COMP), comp);
    assert_eq!(bare_show(&bare, LOG), hand);
    // skipping again keeps writing the other path
    c.on_hand_edit = OnHandEdit::SkipPath;
    let o = run_copy(&s, &c, &mut new_git(&c)).unwrap();
    assert_eq!(o.status, Status::HandEdit);
    assert_eq!(bare_show(&bare, COMP), comp2);
    assert_eq!(bare_show(&bare, LOG), hand);
}

#[test]
fn a_push_race_is_retried_on_the_new_head() {
    let s = server("r1");
    let base = tmp("r1-b");
    import_chain(&s, &base, None);
    let bare = seed(&base, |_| {});
    let mut c = cfg(&base, &bare, Mode::Verify);
    assert_eq!(
        run_copy(&s, &c, &mut new_git(&c)).unwrap().status,
        Status::Ok
    );
    let new = "# Irrigation component (synthetic sample)\n\nRaced.\n";
    set_body(&s, COMP, new);
    c.mode = Mode::Write;
    let mut g = new_git(&c);
    let fired = Arc::new(AtomicBool::new(false));
    let (b2, bare2, f2) = (base.clone(), bare.clone(), fired.clone());
    g.before = Some(Box::new(move |argv| {
        if argv.first().map(String::as_str) == Some("push") && !f2.swap(true, Ordering::SeqCst) {
            // someone pushes a design doc just before our push
            hand_edit(&b2, &bare2, "docs/design/other.md", "# other\n\nnew\n", 7);
        }
    }));
    let o = run_copy(&s, &c, &mut g).unwrap();
    assert!(fired.load(Ordering::SeqCst));
    assert_eq!(o.status, Status::Ok);
    assert!(o.pushed);
    assert_eq!(g.log.iter().filter(|a| a[0] == "push").count(), 2);
    assert_eq!(bare_show(&bare, COMP), new);
    assert_eq!(bare_show(&bare, "docs/design/other.md"), "# other\n\nnew\n");
    assert_eq!(git(&bare, &["rev-list", "--count", "main"]).trim(), "3");
}

#[test]
fn a_busy_lock_gives_exit_75() {
    let base = tmp("busy");
    let c = cfg(&base, &base.join("nowhere.git"), Mode::Verify);
    let held = copy::acquire(&c).unwrap();
    let e = copy::acquire(&c).unwrap_err();
    assert!(matches!(e, CopyError::Busy));
    assert_eq!(e.exit_code(), 75);
    // the binary checks the lock before it opens any door
    let conf = base.join("flynnos.toml");
    std::fs::write(
        &conf,
        format!(
            "[copy]\nstate_dir = \"{}\"\nrepo_dir = \"{}\"\n",
            c.state_dir.display(),
            c.repo_dir.display()
        ),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_flynnos-copy"))
        .args(["copy", "--config", conf.to_str().unwrap(), "--", "true"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(75));
    assert!(out.stdout.is_empty());
    drop(held);
}

#[test]
fn a_symlink_on_an_owned_path_stops_the_run_and_nothing_leaves_the_clone() {
    let s = server("l1");
    let base = tmp("l1-b");
    import_chain(&s, &base, None);
    let outside = base.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let out2 = outside.clone();
    let bare = seed(&base, move |w| {
        std::fs::remove_dir_all(w.join("docs/components")).unwrap();
        std::os::unix::fs::symlink(&out2, w.join("docs/components")).unwrap();
    });
    for mode in [Mode::Verify, Mode::Write] {
        let c = cfg(&base, &bare, mode);
        let e = run_copy(&s, &c, &mut new_git(&c)).unwrap_err();
        assert!(matches!(e, CopyError::Unsafe(_)), "{e}");
        assert_eq!(e.class(), "unsafe");
    }
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
}

#[test]
fn a_file_name_that_looks_like_an_option_is_only_a_name() {
    let s = server("d1");
    let base = tmp("d1-b");
    import_chain(
        &s,
        &base,
        Some(("-rf.md", "# Dash name (synthetic)\n\nWords.\n")),
    );
    let bare = seed(&base, |_| {});
    let mut c = cfg(&base, &bare, Mode::Write);
    c.mode = Mode::Write;
    let mut g = new_git(&c);
    let o = run_copy(&s, &c, &mut g).unwrap();
    assert!(o.pushed, "{:?}", o.counts);
    assert_eq!(
        bare_show(&bare, "docs/source/-rf.md"),
        "# Dash name (synthetic)\n\nWords.\n"
    );
    let add = g.log.iter().find(|a| a[0] == "add").unwrap();
    assert_eq!(add[1], "--");
    assert!(add[2..].iter().all(|p| p.starts_with("docs/")));
}

#[test]
fn the_key_file_is_never_read_into_any_output() {
    let s = server("k1");
    let base = tmp("k1-b");
    import_chain(&s, &base, None);
    let bare = seed(&base, |_| {});
    let key = base.join("deploy-key");
    let hosts = base.join("known_hosts");
    std::fs::write(&key, "KEYMARKER-5c1e9f\n").unwrap();
    std::fs::write(&hosts, "HOSTSMARKER-77aa\n").unwrap();
    let mut c = cfg(&base, &bare, Mode::Write);
    c.deploy_key_path = Some(key.clone());
    c.known_hosts_path = Some(hosts.clone());
    set_body(
        &s,
        COMP,
        "# Irrigation component (synthetic sample)\n\nKey test.\n",
    );
    let ssh = ssh_command(&key, &hosts);
    let mut g = Git::new("git", &c.repo_dir, ssh, NOW);
    let o = run_copy(&s, &c, &mut g).unwrap();
    let last = base.join("state/last.json");
    o.last(NOW).save(&last).unwrap();
    let mut seen = vec![
        o.summary_json().to_string(),
        o.report.clone(),
        std::fs::read_to_string(&last).unwrap(),
        git(&bare, &["log", "-p", "--format=fuller", "main"]),
        format!("{:?}", g.log),
    ];
    seen.push(std::fs::read_to_string(base.join("state/copy-state.json")).unwrap());
    for t in seen {
        assert!(
            !t.contains("KEYMARKER") && !t.contains("HOSTSMARKER"),
            "leak"
        );
    }
}

#[test]
fn the_failure_comment_is_counts_and_a_class() {
    let t = copy::failure_text(
        "hand_edit",
        None,
        &[("hand_edits".to_string(), 2u64)].into_iter().collect(),
    );
    assert_eq!(t, "nightly copy: hand_edit, hand_edits 2");
}
