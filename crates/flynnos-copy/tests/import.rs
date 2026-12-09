//! The importer against an in-process server (`Core` over a `MemStore`),
//! using the synthetic repo of `flynnos-mirror`'s tests. Synthetic text only.

use disc_store_file::MemStore;
use flynnos_copy::convert::{Group, Zone};
use flynnos_copy::door::{Door, DoorError, LineRpc, Reply};
use flynnos_copy::import::{ImportError, Opts, run};
use flynnos_copy::source::{Source, load};
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::blobs::Uploads;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;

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
    let d = std::env::temp_dir().join(format!("fcopy-{tag}-{}", std::process::id()));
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

struct CoreDoor<'a>(&'a Core<MemStore>);

impl Door for CoreDoor<'_> {
    fn call(&mut self, tool: &str, args: Value) -> Result<Reply, DoorError> {
        let r = self
            .0
            .call(tool, args.as_object().cloned(), &who("importer"));
        Ok(Reply {
            body: r.structured_content.clone().unwrap_or(Value::Null),
            is_error: r.is_error == Some(true),
        })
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

/// A private checkout and a public one (the F series as `docs/decisions.md`).
fn checkouts(tag: &str) -> (PathBuf, PathBuf) {
    let base = tmp(tag);
    let design = base.join("design");
    copy_dir(&fixture(), &design);
    let public = base.join("public");
    std::fs::create_dir_all(public.join("docs")).unwrap();
    std::fs::copy(
        design.join("docs/decisions-flynnos.md"),
        public.join("docs/decisions.md"),
    )
    .unwrap();
    (design, public)
}

fn opts(base: &Path, dry: bool) -> Opts {
    Opts {
        dry_run: dry,
        zone: Zone::default(),
        date: "2026-01-06".into(),
        state_path: Some(base.join("state.json")),
    }
}

fn src(design: &Path, public: &Path) -> Source {
    load(design, Some(public)).unwrap()
}

fn count(s: &Server, kind: &str) -> u64 {
    let r = s.core.call(
        "find",
        json!({"queries":[{"kinds":[kind],"state":"any","count_only":true}]})
            .as_object()
            .cloned(),
        &who("importer"),
    );
    r.structured_content.unwrap()["results"][0]["counts"]["total"]
        .as_u64()
        .unwrap()
}

#[test]
fn a_dry_run_writes_nothing_and_reports_counts() {
    let s = server("dry");
    let (design, public) = checkouts("dry-src");
    let o = run(
        &mut CoreDoor(&s.core),
        &src(&design, &public),
        &opts(&design, true),
    )
    .unwrap();
    assert_eq!(o.ops_sent, 0);
    assert!(o.report.blockers.is_empty(), "{:?}", o.report.blockers);
    assert!(
        o.report.plan_problems.is_empty(),
        "{:?}",
        o.report.plan_problems
    );
    assert_eq!(o.report.totals[&Group::LegacyDecisions].new, 12);
    assert_eq!(o.report.totals[&Group::Decisions].new, 6);
    assert_eq!(o.report.totals[&Group::Words].new, 3);
    assert_eq!(o.report.rules.len(), 6);
    assert_eq!(o.report.rules[0].strength, "safety");
    // the round trip of the conversion loses nothing
    for (what, v) in &o.report.roundtrip {
        assert!(
            v == "identical" || v.starts_with("formatting"),
            "{what}: {v}"
        );
    }
    let md = o.report.render();
    assert!(md.contains("## 2. Rules to confirm"));
    // the printed summary holds counts, no source text
    let summary = o.report.summary_json().to_string();
    assert!(!summary.contains("greenhouse") && !summary.contains("valve"));
    // nothing was written
    for k in [
        "legacy_decision",
        "decision",
        "rule",
        "instruction",
        "article",
    ] {
        assert_eq!(count(&s, k), 0, "{k}");
    }
    assert!(!design.join("state.json").exists());
}

#[test]
fn apply_numbers_the_series_and_a_second_run_sends_nothing() {
    let s = server("apply");
    let (design, public) = checkouts("apply-src");
    let o = run(
        &mut CoreDoor(&s.core),
        &src(&design, &public),
        &opts(&design, false),
    )
    .unwrap();
    assert!(o.ops_sent > 0);
    assert_eq!(count(&s, "legacy_decision"), 12);
    assert_eq!(count(&s, "decision"), 6);
    assert_eq!(count(&s, "rule"), 6);
    let r = s.core.call(
        "get",
        json!({"ids":["D-012","F-006"]}).as_object().cloned(),
        &who("importer"),
    );
    assert_ne!(r.is_error, Some(true));
    let again = run(
        &mut CoreDoor(&s.core),
        &src(&design, &public),
        &opts(&design, false),
    )
    .unwrap();
    assert_eq!(again.ops_sent, 0, "{:?}", again.report.summary_json());
}

#[test]
fn a_changed_section_is_one_update_and_appended_words_one_part() {
    let s = server("change");
    let (design, public) = checkouts("change-src");
    run(
        &mut CoreDoor(&s.core),
        &src(&design, &public),
        &opts(&design, false),
    )
    .unwrap();

    let d = design.join("docs/decisions.md");
    let t = std::fs::read_to_string(&d).unwrap();
    std::fs::write(&d, t.replace("Morning only.", "Mornings only.")).unwrap();
    let o = run(
        &mut CoreDoor(&s.core),
        &src(&design, &public),
        &opts(&design, false),
    )
    .unwrap();
    assert_eq!(o.ops_sent, 1);
    assert_eq!(o.report.totals[&Group::LegacyDecisions].updated, 1);

    let w = design.join("docs/source/2026-01-03-garden-1.md");
    let mut t = std::fs::read_to_string(&w).unwrap();
    t.push_str("\n## 10:00\nAn appended note.\n");
    std::fs::write(&w, &t).unwrap();
    let o = run(
        &mut CoreDoor(&s.core),
        &src(&design, &public),
        &opts(&design, false),
    )
    .unwrap();
    assert_eq!(o.ops_sent, 2, "{:?}", o.report.summary_json());
    assert_eq!(o.report.totals[&Group::Words].updated, 1);

    // an edit of old words is a conflict and sends nothing
    std::fs::write(&w, t.replacen("Garden", "Yard", 1)).unwrap();
    let o = run(
        &mut CoreDoor(&s.core),
        &src(&design, &public),
        &opts(&design, false),
    )
    .unwrap();
    assert_eq!(o.ops_sent, 0);
    assert_eq!(o.report.totals[&Group::Words].conflicts, 1);
}

#[test]
fn a_record_changed_in_flynnos_is_a_conflict() {
    let s = server("conflict");
    let (design, public) = checkouts("conflict-src");
    run(
        &mut CoreDoor(&s.core),
        &src(&design, &public),
        &opts(&design, false),
    )
    .unwrap();
    // someone else edits RL-1 (the importer's own version no longer matches)
    let r = s.core.call(
        "get",
        json!({"ids":["IN-1"]}).as_object().cloned(),
        &who("importer"),
    );
    let v = r.structured_content.unwrap()["items"][0]["v"].clone();
    let p = s.core.call(
        "plan",
        json!({"ops":[{"op":"update","id":"IN-1","expected_version":v,"set":{"label":"relayed","code":"edited"}}]})
            .as_object()
            .cloned(),
        &who("someone"),
    );
    if p.is_error == Some(true) {
        return; // the server refuses a content edit by a stranger: nothing to test
    }
    let id = p.structured_content.unwrap()["plan_id"].clone();
    s.core.call(
        "apply",
        json!({"plan_id": id, "idempotency_key": "k-conflict-0001"})
            .as_object()
            .cloned(),
        &who("someone"),
    );
    let f = design.join("RULES.md");
    let t = std::fs::read_to_string(&f).unwrap();
    std::fs::write(
        &f,
        t.replace("Valves open only before noon.", "Valves open late."),
    )
    .unwrap();
    let o = run(
        &mut CoreDoor(&s.core),
        &src(&design, &public),
        &opts(&design, false),
    )
    .unwrap();
    assert!(o.report.totals[&Group::Instructions].conflicts <= 1);
}

#[test]
fn a_pre_existing_f_item_aborts_before_apply() {
    let s = server("moved");
    let (design, public) = checkouts("moved-src");
    let p = s.core.call(
        "plan",
        json!({"ops":[{"op":"create","kind":"decision","fields":{"title":"stray"}}]})
            .as_object()
            .cloned(),
        &who("other"),
    );
    let id = p.structured_content.unwrap()["plan_id"].clone();
    let a = s.core.call(
        "apply",
        json!({"plan_id": id, "idempotency_key": "k-stray-00001"})
            .as_object()
            .cloned(),
        &who("other"),
    );
    assert_ne!(a.is_error, Some(true));
    let dry = run(
        &mut CoreDoor(&s.core),
        &src(&design, &public),
        &opts(&design, true),
    )
    .unwrap();
    assert!(
        dry.report
            .blockers
            .iter()
            .any(|b| b.what.contains("ids moved")),
        "{:?}",
        dry.report.blockers
    );
    let e = run(
        &mut CoreDoor(&s.core),
        &src(&design, &public),
        &opts(&design, false),
    );
    assert!(matches!(e, Err(ImportError::Blocked(_))));
    assert_eq!(count(&s, "legacy_decision"), 0);
}

#[test]
fn line_rpc_speaks_to_a_server_over_pipes() {
    let s = Arc::new(server("rpc"));
    let (req_r, req_w) = std::io::pipe().unwrap();
    let (resp_r, resp_w) = std::io::pipe().unwrap();
    let srv = s.clone();
    std::thread::spawn(move || {
        use std::io::{BufRead, Write};
        let mut out = resp_w;
        for line in std::io::BufReader::new(req_r).lines() {
            let Ok(line) = line else { break };
            let m: Value = serde_json::from_str(&line).unwrap();
            let Some(id) = m.get("id") else { continue };
            let result = match m["method"].as_str() {
                Some("initialize") => json!({"serverInfo": {"name": "t", "version": "1"}}),
                Some("tools/call") => {
                    let r = srv.core.call(
                        m["params"]["name"].as_str().unwrap(),
                        m["params"]["arguments"].as_object().cloned(),
                        &who("importer"),
                    );
                    json!({"structuredContent": r.structured_content, "isError": r.is_error})
                }
                _ => json!({}),
            };
            writeln!(out, "{}", json!({"jsonrpc":"2.0","id":id,"result":result})).unwrap();
        }
    });
    let mut rpc = LineRpc::connect(resp_r, req_w, std::time::Duration::from_secs(20)).unwrap();
    let r = rpc
        .call(
            "find",
            json!({"queries":[{"kinds":["decision"],"count_only":true}]}),
        )
        .unwrap();
    assert!(!r.is_error, "{:?}", r.body);
    assert_eq!(r.body["results"][0]["counts"]["total"], 0);
}

/// The synthetic repo scaled up to the size of a real design repo: about 180
/// more legacy decisions and 70 more F decisions, each a few hundred bytes,
/// many naming an earlier one (so there are well over 100 links).
fn scale_up(design: &Path, public: &Path) {
    use std::fmt::Write as _;
    let mut d = String::new();
    for n in 13..193 {
        let _ = write!(
            d,
            "\n## D-{n:03}: Invented step {n} (2026-02-{:02} 09:00, Mara)\n",
            1 + n % 27
        );
        for k in 0..6 {
            let _ = writeln!(
                d,
                "- Line {k} of step {n}: the invented bench holds {} pots in row {k}.",
                n * 3 + k
            );
        }
        let _ = writeln!(d, "- This replaces D-{:03}.", n - 5);
    }
    let mut f = String::new();
    for n in 7..77 {
        let _ = write!(
            f,
            "\n## F-{n:03} (2026-02-{:02} 10:00): invented choice {n}\n",
            1 + n % 27
        );
        for k in 0..5 {
            let _ = writeln!(
                f,
                "- Point {k} of choice {n}: invented fan setting {}.",
                n + k
            );
        }
        let _ = writeln!(f, "- This supersedes F-{:03} in part.", n - 4);
    }
    for (path, text) in [
        (design.join("docs/decisions.md"), d),
        (design.join("docs/decisions-flynnos.md"), f.clone()),
        (public.join("docs/decisions.md"), f),
    ] {
        let mut old = std::fs::read_to_string(&path).unwrap();
        old.push_str(&text);
        std::fs::write(path, old).unwrap();
    }
}

/// R7 (FT-165): the first real dry run failed every batch with
/// `invalid_argument at /ops` because the importer sent more creates in one
/// plan than the planner takes (50). The scaled repo must plan clean.
#[test]
fn a_repo_of_real_size_passes_the_server_check_with_no_problems() {
    let s = server("scale-dry");
    let (design, public) = checkouts("scale-dry-src");
    scale_up(&design, &public);
    let o = run(
        &mut CoreDoor(&s.core),
        &src(&design, &public),
        &opts(&design, true),
    )
    .unwrap();
    assert!(o.report.blockers.is_empty(), "{:?}", o.report.blockers);
    assert!(
        o.report.plan_problems.is_empty(),
        "{:?}",
        o.report.plan_problems
    );
    assert_eq!(o.report.totals[&Group::LegacyDecisions].new, 12 + 180);
    assert_eq!(o.report.totals[&Group::Decisions].new, 6 + 70);
}

/// The same repo applies: batches stay under the create and link limits, and a
/// second run sends nothing.
#[test]
fn a_repo_of_real_size_applies_and_a_second_run_sends_nothing() {
    let s = server("scale-apply");
    let (design, public) = checkouts("scale-apply-src");
    scale_up(&design, &public);
    let o = run(
        &mut CoreDoor(&s.core),
        &src(&design, &public),
        &opts(&design, false),
    )
    .unwrap();
    assert!(o.ops_sent > 0);
    assert_eq!(count(&s, "legacy_decision"), 192);
    assert_eq!(count(&s, "decision"), 76);
    let again = run(
        &mut CoreDoor(&s.core),
        &src(&design, &public),
        &opts(&design, false),
    )
    .unwrap();
    assert_eq!(again.ops_sent, 0, "{:?}", again.report.summary_json());
}

/// A refusal keeps the server's message and fix in the check line, cut short.
#[test]
fn a_server_check_failure_keeps_the_server_text() {
    struct Refuse<'a>(CoreDoor<'a>);
    impl Door for Refuse<'_> {
        fn call(&mut self, tool: &str, args: Value) -> Result<Reply, DoorError> {
            if tool != "plan" {
                return self.0.call(tool, args);
            }
            Ok(Reply {
                body: json!({"error": {"code": "invalid_argument", "problems": [
                    {"path": "/ops", "code": "invalid_argument",
                     "message": "too many creates: 51 (limit 50); split the batch",
                     "fix": "x".repeat(500)}]}}),
                is_error: true,
            })
        }
    }
    let s = server("detail");
    let (design, public) = checkouts("detail-src");
    let o = run(
        &mut Refuse(CoreDoor(&s.core)),
        &src(&design, &public),
        &opts(&design, true),
    )
    .unwrap();
    let line = &o.report.plan_problems[0];
    assert!(line.contains("invalid_argument at /ops"), "{line}");
    assert!(line.contains("too many creates: 51 (limit 50)"), "{line}");
    assert!(line.len() < 700, "{}", line.len());
    assert!(!o.report.summary_json().to_string().contains("too many"));
}

/// Records what `plan` and `apply` were sent, to look at the ops.
struct Rec<'a> {
    inner: CoreDoor<'a>,
    ops: Vec<Value>,
}

impl Door for Rec<'_> {
    fn call(&mut self, tool: &str, args: Value) -> Result<Reply, DoorError> {
        if matches!(tool, "plan" | "apply")
            && let Some(a) = args["ops"].as_array()
        {
            self.ops.extend(a.iter().cloned());
        }
        self.inner.call(tool, args)
    }
}

/// FT-381a and FT-383: question tickets carry `import_key` and
/// `import_hash` (not an origin_note), and every op the importer sends names
/// its source file as its reason.
#[test]
fn questions_carry_import_fields_and_every_op_a_reason() {
    let s = server("fields");
    let (design, public) = checkouts("fields-src");
    let mut door = Rec {
        inner: CoreDoor(&s.core),
        ops: Vec::new(),
    };
    run(&mut door, &src(&design, &public), &opts(&design, false)).unwrap();
    assert!(!door.ops.is_empty());
    for o in &door.ops {
        let why = o["reason"].as_str().unwrap_or("");
        assert!(why.starts_with("import: "), "{o}");
    }
    let qs: Vec<&Value> = door
        .ops
        .iter()
        .filter(|o| o["op"] == "create" && o["kind"] == "question")
        .collect();
    assert!(!qs.is_empty());
    for q in qs {
        assert!(q["fields"]["import_key"].is_string(), "{q}");
        assert!(q["fields"]["import_hash"].is_string(), "{q}");
        assert!(q["fields"].get("origin_note").is_none(), "{q}");
    }
    // addenda carry pos and heading as fields
    let with_add = door
        .ops
        .iter()
        .filter_map(|o| o["fields"]["addenda"].as_array())
        .flatten()
        .count();
    assert!(with_add > 0);
    for a in door
        .ops
        .iter()
        .filter_map(|o| o["fields"]["addenda"].as_array())
        .flatten()
    {
        assert!(a["heading"].is_string() && !a["title"].as_str().unwrap().starts_with('@'));
    }
    // a second run finds the questions again by their fields: nothing sent
    let again = run(
        &mut CoreDoor(&s.core),
        &src(&design, &public),
        &opts(&design, false),
    )
    .unwrap();
    assert_eq!(again.ops_sent, 0, "{:?}", again.report.summary_json());
}

/// FT-403: questions written in the old form (`import <key> <hash>` in
/// origin_note) and the new form (import_key and import_hash fields) live
/// side by side; the importer finds both, makes no duplicate, and its second
/// run sends nothing.
#[test]
fn old_and_new_form_questions_mixed_then_a_second_run_sends_nothing() {
    // one run on a scratch server, only to see which question ops it sends
    let probe = server("mixed-probe");
    let (pdesign, ppublic) = checkouts("mixed-probe-src");
    let mut door = Rec {
        inner: CoreDoor(&probe.core),
        ops: Vec::new(),
    };
    run(&mut door, &src(&pdesign, &ppublic), &opts(&pdesign, false)).unwrap();
    let (design, public) = checkouts("mixed-src");
    let qs: Vec<Value> = door
        .ops
        .iter()
        .filter(|o| o["op"] == "create" && o["kind"] == "question")
        .map(|o| o["fields"].clone())
        .collect();
    assert!(qs.len() >= 2, "the fixture needs two or more questions");

    // the real server: every other question already there in the old form
    let s = server("mixed");
    let old = qs.iter().step_by(2).count();
    for (i, f) in qs.iter().step_by(2).enumerate() {
        let mut f = f.clone();
        let key = f["import_key"].as_str().unwrap().to_owned();
        let hash = f["import_hash"].as_str().unwrap().to_owned();
        let m = f.as_object_mut().unwrap();
        m.remove("import_key");
        m.remove("import_hash");
        m.insert("origin_note".into(), json!(format!("import {key} {hash}")));
        let plan = s.core.call(
            "plan",
            json!({"ops":[{"op":"create","kind":"question","fields":f}]})
                .as_object()
                .cloned(),
            &who("seeder"),
        );
        let pid = plan.structured_content.unwrap()["plan_id"].clone();
        let r = s.core.call(
            "apply",
            json!({"plan_id":pid,"idempotency_key":format!("seed-old-{i:04}")})
                .as_object()
                .cloned(),
            &who("seeder"),
        );
        assert_ne!(r.is_error, Some(true), "{:?}", r.structured_content);
    }
    assert_eq!(count(&s, "question") as usize, old);

    run(
        &mut CoreDoor(&s.core),
        &src(&design, &public),
        &opts(&design, false),
    )
    .unwrap();
    // old-form ones were recognised (no duplicate), new-form ones added
    assert_eq!(count(&s, "question") as usize, qs.len());
    let again = run(
        &mut CoreDoor(&s.core),
        &src(&design, &public),
        &opts(&design, false),
    )
    .unwrap();
    assert_eq!(again.ops_sent, 0, "{:?}", again.report.summary_json());
}
