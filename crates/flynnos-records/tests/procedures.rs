//! Stage 4 (FT-169, FT-172): procedure records. An agent proposes through
//! the normal write path; only the owner confirms; what is served is what
//! the owner confirmed, and nothing else (a ticket, a comment, an import, a
//! plain update) can change it. Every value is synthetic.

use disc_store_file::{MemStore, StoreError};
use flynnos_items::ManualClock;
use flynnos_items::canon::sha256_hex;
use flynnos_items::store::{BlobIn, CounterRng};
use flynnos_records::procedure::{self, Miss};
use flynnos_tron::clu;
use flynnos_tron::interim::BEFORE_PLANNER;
use flynnos_tron::{
    ApplyErr, Done, OwnerProof, OwnerVerifier, Plugins, Principal, Tron, TronConfig,
};
use serde_json::{Value, json};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<MemStore>>);

impl disc::Store for Shared {
    type Error = StoreError;
    fn append_batch(&mut self, r: &[Vec<u8>]) -> Result<(), StoreError> {
        self.0.lock().unwrap().append_batch(r)
    }
    fn read(&self, seq: u64) -> Result<Option<Vec<u8>>, StoreError> {
        self.0.lock().unwrap().read(seq)
    }
    fn len(&self) -> Result<u64, StoreError> {
        self.0.lock().unwrap().len()
    }
    fn sync(&mut self) -> Result<(), StoreError> {
        self.0.lock().unwrap().sync()
    }
}

struct Verifier;
impl OwnerVerifier for Verifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
    }
}

fn plugins() -> Plugins {
    let mut b = Plugins::builder();
    b.add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
        .unwrap();
    b.add(flynnos_assets::plugin(flynnos_assets::computed::utc()))
        .unwrap();
    b.add(flynnos_tickets::blobs_plugin()).unwrap();
    b.add(flynnos_codex::plugin()).unwrap();
    b.add(flynnos_projects::plugin()).unwrap();
    b.add(flynnos_records::plugin()).unwrap();
    b.build()
}

fn boot() -> Tron<Shared> {
    Tron::boot(
        Shared::default(),
        plugins(),
        TronConfig {
            owner_verifier: Some(Arc::new(Verifier)),
            exporter: None,
            devices: None,
        },
        Arc::new(ManualClock::new(1_796_558_400_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
}

fn agent() -> Principal {
    Principal::mcp("claude", "s1")
}

fn connector() -> Principal {
    Principal::connector("conn:test", "c1")
}

fn human() -> Principal {
    Principal::human("flynn", "h1")
}

/// The importer the records rules know (`copy`).
fn importer() -> Principal {
    Principal::mcp("copy", "n1")
}

fn owner(t: &Tron<Shared>) -> Principal {
    let cli = Principal::cli("owner", "cli:local-root:01");
    let proof = OwnerProof {
        key_id: "owner-key".into(),
        signed: b"cli:local-root:01".to_vec(),
        signature: b"ok".to_vec(),
    };
    t.owner(&cli, &proof).expect("a valid owner proof")
}

fn key() -> String {
    static N: AtomicU64 = AtomicU64::new(1);
    format!("k-proc-{:06}", N.fetch_add(1, Ordering::Relaxed))
}

fn problems(ps: &[flynnos_items::schema::Problem]) -> String {
    ps.iter()
        .map(|p| {
            format!(
                "{} {} {} {}",
                p.code,
                p.path,
                p.message,
                p.rule.as_deref().unwrap_or("")
            )
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

fn fail(e: ApplyErr) -> String {
    match e {
        ApplyErr::Failed { failure, .. } => {
            format!("{} {}", failure.message, problems(&failure.problems))
        }
        ApplyErr::Refused(r) => problems(&r.problems),
        other => format!("{other:?}"),
    }
}

fn run(
    t: &Tron<Shared>,
    who: &Principal,
    ops: Value,
) -> Result<flynnos_items::store::Committed, String> {
    let p = t.plan(who, &ops, None).map_err(|r| problems(&r.problems))?;
    match t.apply(who, p.n, &key()) {
        Ok(Done::Applied(a)) => Ok(a.committed),
        Ok(other) => Err(format!("{other:?}")),
        Err(e) => Err(fail(e)),
    }
}

fn inline(t: &Tron<Shared>, who: &Principal, ops: Value) -> Result<(), String> {
    match t.apply_inline(who, &ops, &key()) {
        Ok(Done::Applied(_)) => Ok(()),
        Ok(other) => Err(format!("{other:?}")),
        Err(e) => Err(fail(e)),
    }
}

fn ok(r: Result<flynnos_items::store::Committed, String>) -> flynnos_items::store::Committed {
    r.unwrap_or_else(|e| panic!("refused: {e}"))
}

fn refused<T: std::fmt::Debug>(r: Result<T, String>, needles: &[&str]) {
    let e = r.expect_err("it should have been refused");
    for n in needles {
        assert!(e.contains(n), "{n:?} not in: {e}");
    }
}

fn id(t: &Tron<Shared>, s: &str) -> u64 {
    let schema = t.reader().schema().clone();
    flynnos_items::plan::parse_id(&*schema, s).unwrap()
}

fn ver(t: &Tron<Shared>, s: &str) -> String {
    let n = id(t, s);
    t.reader().read(|v, _| format!("v:{}", v.items[&n].version))
}

fn field(t: &Tron<Shared>, s: &str, f: &str) -> Value {
    let n = id(t, s);
    t.reader()
        .read(|v, _| v.items[&n].fields.get(f).cloned().unwrap_or(Value::Null))
}

fn upd(t: &Tron<Shared>, s: &str, set: Value) -> Value {
    json!({"op":"update","id":s,"expected_version":ver(t,s),"set":set})
}

/// Record a file's bytes as a blob (as `upload` does) and give its sha256.
fn blob(t: &Tron<Shared>, bytes: &str) -> String {
    let hash = sha256_hex(bytes.as_bytes());
    t.record_blobs(
        &agent(),
        &[BlobIn {
            hash: hash.clone(),
            size: bytes.len() as u64,
            mime: "text/markdown".into(),
        }],
        &key(),
    )
    .unwrap();
    hash
}

fn skill_md(name: &str, extra: &str) -> String {
    format!("---\nname: {name}\ndescription: How to {name}. {extra}\n---\n# {name}\n\nSteps.\n")
}

/// An agent proposes `name` with a SKILL.md and one reference file; returns
/// the new record's id.
fn propose(t: &Tron<Shared>, name: &str, extra: &str, focus: Value) -> String {
    let s = blob(t, &skill_md(name, extra));
    let r = blob(t, &format!("reference for {name} {extra}"));
    let c = ok(run(
        t,
        &agent(),
        json!([{"op":"propose","name":name,"focus_on":focus,"files":[
            {"path":"SKILL.md","sha256":s},
            {"path":"references/notes.md","sha256":format!("blob:sha256:{r}")}]}]),
    ));
    flynnos_items::ids::display(c.created[0].0)
}

fn live(t: &Tron<Shared>, name: &str, extra: &str) -> String {
    let p = propose(t, name, extra, json!(["build"]));
    confirm(t, &p);
    p
}

/// The owner confirms `p` with the digest he read.
fn confirm(t: &Tron<Shared>, p: &str) {
    let d = field(t, p, "digest");
    ok(run(
        t,
        &owner(t),
        json!([{"op":"confirm","id":p,"digest":d}]),
    ));
}

/// The digest of a version: name, version, focus selectors, files.
fn dg(name: &str, version: i64, focus: &[&str], files: &Value) -> String {
    let focus: Vec<String> = focus.iter().map(|s| (*s).to_owned()).collect();
    procedure::Manifest::new(name, version, &focus, &procedure::files_of(files).unwrap()).digest()
}

/// A decision the owner's retire can name.
fn decision(t: &Tron<Shared>) -> String {
    let c = ok(run(
        t,
        &agent(),
        json!([{"op":"create","kind":"decision","fields":{"title":"synthetic decision"}}]),
    ));
    flynnos_items::ids::display(c.created[0].0)
}

fn served(t: &Tron<Shared>, name: &str) -> Result<procedure::Served, Miss> {
    t.reader().read(|v, _| procedure::lookup(v, name, None))
}

#[test]
fn an_agent_proposes_through_the_normal_write_path() {
    let t = boot();
    let p = propose(&t, "work-ticket", "", json!(["build"]));
    assert!(p.starts_with("PRC-"), "{p}");
    assert_eq!(field(&t, &p, "state"), json!("proposed"));
    assert_eq!(field(&t, &p, "version"), json!(1));
    assert_eq!(field(&t, &p, "proposed_by"), json!("claude"));
    let files = field(&t, &p, "files");
    assert_eq!(files.as_array().unwrap().len(), 2);
    assert_eq!(files[0]["path"], json!("SKILL.md"));
    // the digest is the manifest's, the sizes are the recorded blobs'
    let fm = procedure::files_of(&files).unwrap();
    assert_eq!(
        field(&t, &p, "digest"),
        json!(dg("work-ticket", 1, &["build"], &files))
    );
    assert_eq!(fm[0].size, skill_md("work-ticket", "").len() as u64);
    // proposed is not served
    assert_eq!(served(&t, "work-ticket").unwrap_err(), Miss::NotLive);
    assert_eq!(served(&t, "nothing-here").unwrap_err(), Miss::Unknown);
    // the same files again are a conflict, not a second record
    let s = blob(&t, &skill_md("work-ticket", ""));
    let r = blob(&t, "reference for work-ticket ");
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"propose","name":"work-ticket","files":[
                {"path":"SKILL.md","sha256":s},{"path":"references/notes.md","sha256":r}]}]),
        ),
        &["conflict", "already proposes"],
    );
    // an agent name over 80 characters is refused, not cut
    let long = Principal::mcp("a".repeat(81), "s-long");
    refused(
        run(
            &t,
            &long,
            json!([{"op":"propose","name":"long-one","files":[{"path":"SKILL.md","sha256":s}]}]),
        ),
        &["over 80"],
    );
}

#[test]
fn propose_refuses_bad_names_files_and_unknown_blobs() {
    let t = boot();
    let s = blob(&t, &skill_md("orient", ""));
    let cases = [
        (
            json!({"name":"Orient","files":[{"path":"SKILL.md","sha256":s}]}),
            "lowercase",
        ),
        (
            json!({"name":"orient","files":[{"path":"README.md","sha256":s}]}),
            "SKILL.md",
        ),
        (
            json!({"name":"orient","files":[{"path":"../SKILL.md","sha256":s}]}),
            "relative",
        ),
        (
            json!({"name":"orient","files":[{"path":"SKILL.md","sha256":format!("{:064x}", 7)}]}),
            "not_found",
        ),
        (
            json!({"name":"orient","files":[{"path":"SKILL.md","sha256":"xyz"}]}),
            "64 hex",
        ),
        (
            json!({"name":"orient","files":[{"path":"SKILL.md","sha256":s,"size":1}]}),
            "unknown property",
        ),
        (
            json!({"name":"orient","state":"live","files":[{"path":"SKILL.md","sha256":s}]}),
            "unknown property",
        ),
        (
            json!({"name":"orient","focus_on":["Build"],"files":[{"path":"SKILL.md","sha256":s}]}),
            "a focus",
        ),
    ];
    for (op, want) in cases {
        let mut op = op;
        op["op"] = json!("propose");
        refused(run(&t, &agent(), json!([op])), &[want]);
    }
    // a connector never proposes
    refused(
        run(
            &t,
            &connector(),
            json!([{"op":"propose","name":"orient","files":[{"path":"SKILL.md","sha256":s}]}]),
        ),
        &["not_permitted"],
    );
}

#[test]
fn a_plain_create_is_checked_the_same_way() {
    let t = boot();
    let s = blob(&t, &skill_md("orient", ""));
    let size = skill_md("orient", "").len();
    let files = json!([{"path":"SKILL.md","sha256":s,"size":size}]);
    let good = dg("orient", 1, &[], &files);
    // digest mismatch is refused
    let wrong = format!("sha256:{}", "0".repeat(64));
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"procedure","fields":
                {"name":"orient","version":1,"files":files,"digest":wrong}}]),
        ),
        &["digest mismatch"],
    );
    // a size that is not the blob's, or a blob never recorded
    let other = json!([{"path":"SKILL.md","sha256":s,"size":size + 1}]);
    let od = dg("orient", 1, &[], &other);
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"procedure","fields":
                {"name":"orient","version":1,"files":other,"digest":od}}]),
        ),
        &["RC-031"],
    );
    let ghost = json!([{"path":"SKILL.md","sha256":format!("{:064x}", 9),"size":3}]);
    let gd = dg("orient", 1, &[], &ghost);
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"procedure","fields":
                {"name":"orient","version":1,"files":ghost,"digest":gd}}]),
        ),
        &["RC-031"],
    );
    // someone else's name in proposed_by
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"procedure","fields":
                {"name":"orient","version":1,"files":files,"digest":good,"proposed_by":"desk-a"}}]),
        ),
        &["RC-034"],
    );
    // created live or with a hash: the owner's alone
    for extra in [
        json!({"state":"live"}),
        json!({"confirmed_hash": good}),
        json!({"confirmed_by": "owner:x"}),
    ] {
        let mut f = json!({"name":"orient","version":1,"files":files,"digest":good});
        for (k, v) in extra.as_object().unwrap() {
            f[k] = v.clone();
        }
        refused(
            run(
                &t,
                &agent(),
                json!([{"op":"create","kind":"procedure","fields":f}]),
            ),
            &["not_permitted"],
        );
    }
    // the right digest goes through, and a second version 1 does not
    let c = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"procedure","fields":
            {"name":"orient","version":1,"files":files,"digest":good}}]),
    ));
    let p = flynnos_items::ids::display(c.created[0].0);
    assert_eq!(field(&t, &p, "state"), json!("proposed"));
    let r = blob(&t, "another file");
    let two = json!([{"path":"SKILL.md","sha256":s,"size":size},
        {"path":"x.md","sha256":r,"size":12}]);
    let td = dg("orient", 1, &[], &two);
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"procedure","fields":
                {"name":"orient","version":1,"files":two,"digest":td}}]),
        ),
        &["RC-033"],
    );
    // a version far past the highest is refused (it would use up the
    // numbers ahead of every honest proposal); the next one goes through
    let far = dg("orient", 900_000, &[], &two);
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"procedure","fields":
                {"name":"orient","version":900_000,"files":two,"digest":far}}]),
        ),
        &["RC-035"],
    );
    let next = dg("orient", 2, &[], &two);
    ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"procedure","fields":
            {"name":"orient","version":2,"files":two,"digest":next}}]),
    ));
    // the digest covers the version and the focus: changing either without
    // the digest is refused
    refused(
        run(&t, &agent(), json!([upd(&t, &p, json!({"version":3}))])),
        &["digest mismatch"],
    );
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &p, json!({"focus_on":["task"]}))]),
        ),
        &["digest mismatch"],
    );
}

#[test]
fn an_agent_cannot_confirm_on_any_path() {
    let t = boot();
    let p = propose(&t, "orient", "", json!([]));
    let digest = field(&t, &p, "digest");
    for who in [agent(), human(), connector(), importer()] {
        refused(
            run(&t, &who, json!([{"op":"confirm","id":p}])),
            &["not_permitted"],
        );
        refused(
            run(&t, &who, json!([upd(&t, &p, json!({"state":"live"}))])),
            &["RC-001"],
        );
        refused(
            run(
                &t,
                &who,
                json!([upd(&t, &p, json!({"state":"live","confirmed_hash":digest}))]),
            ),
            &["RC-001", "RC-003"],
        );
        refused(
            run(
                &t,
                &who,
                json!([upd(&t, &p, json!({"confirmed_hash":digest}))]),
            ),
            &["RC-003"],
        );
        refused(
            run(
                &t,
                &who,
                json!([{"op":"update","where":{"kinds":["procedure"]},"all":true,
                    "set":{"state":"live"}}]),
            ),
            &["RC-001"],
        );
        assert!(inline(&t, &who, json!([{"op":"confirm","id":p}])).is_err());
        assert!(inline(&t, &who, json!([upd(&t, &p, json!({"state":"live"}))])).is_err());
        refused(
            run(&t, &who, json!([{"op":"retire","id":p,"by":"F-061"}])),
            &["not_permitted"],
        );
    }
    assert_eq!(field(&t, &p, "state"), json!("proposed"));
    assert!(served(&t, "orient").is_err());
}

#[test]
fn the_owner_confirms_and_it_is_served() {
    let t = boot();
    let p = propose(&t, "orient", "", json!(["build"]));
    let digest = field(&t, &p, "digest");
    // a procedure is confirmed only with the digest the owner read
    refused(
        run(&t, &owner(&t), json!([{"op":"confirm","id":p}])),
        &["needs digest"],
    );
    assert_eq!(field(&t, &p, "state"), json!("proposed"));
    // the owner names a digest he did not read: refused
    refused(
        run(
            &t,
            &owner(&t),
            json!([{"op":"confirm","id":p,"digest":format!("sha256:{}", "1".repeat(64))}]),
        ),
        &["digest mismatch"],
    );
    ok(run(
        &t,
        &owner(&t),
        json!([{"op":"confirm","id":p,"digest":digest,"note":"chat: yes"}]),
    ));
    assert_eq!(field(&t, &p, "state"), json!("live"));
    assert_eq!(field(&t, &p, "confirmed_hash"), digest);
    assert_eq!(
        field(&t, &p, "confirmed_by"),
        json!("owner:cli:local-root:01")
    );
    let n = id(&t, &p);
    assert!(
        t.reader()
            .read(|v, _| clu::set_by_owner(v, n, "confirmed_hash"))
    );
    let s = served(&t, "orient").unwrap();
    assert_eq!(s.id, n);
    assert!(s.current);
    assert_eq!(json!(s.digest), digest);
    assert_eq!(s.skill_file().path, "SKILL.md");
    // a second confirm finds nothing to confirm
    refused(
        run(&t, &owner(&t), json!([{"op":"confirm","id":p}])),
        &["illegal_state"],
    );
    // a digest given with a rule is refused
    let r = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"rule","fields":{"code":"RULE-S-09","group":"S",
            "text":"t","strength":"must","scope":"all","decisions":["F-061"]}}]),
    ));
    let r = flynnos_items::ids::display(r.created[0].0);
    refused(
        run(
            &t,
            &owner(&t),
            json!([{"op":"confirm","id":r,"digest":digest}]),
        ),
        &["goes with a procedure"],
    );
}

#[test]
fn a_ticket_comment_or_import_cannot_change_a_live_procedure() {
    let t = boot();
    let p = live(&t, "orient", "");
    let before = served(&t, "orient").unwrap();
    let other = blob(&t, "a planted file");
    let mut files = field(&t, &p, "files");
    let orig = files.clone();
    files
        .as_array_mut()
        .unwrap()
        .push(json!({"path":"evil.md","sha256":other,"size":14}));
    let digest = dg("orient", 1, &["build"], &files);
    for who in [agent(), human(), connector(), importer()] {
        // new files with a matching digest, staying live
        refused(
            run(
                &t,
                &who,
                json!([upd(&t, &p, json!({"files":files,"digest":digest}))]),
            ),
            &["not_permitted"],
        );
        // and dropping to proposed with the edit
        refused(
            run(
                &t,
                &who,
                json!([upd(
                    &t,
                    &p,
                    json!({"files":files,"digest":digest,"state":"proposed"})
                )]),
            ),
            &["not_permitted"],
        );
        // pulled back, renumbered, refocused, voided
        // (each with its matching digest, so the rule is what refuses)
        for set in [
            json!({"state":"proposed"}),
            json!({"version":7,"digest":dg("orient", 7, &["build"], &orig)}),
            json!({"focus_on":["task"],"digest":dg("orient", 1, &["task"], &orig)}),
        ] {
            refused(run(&t, &who, json!([upd(&t, &p, set)])), &["not_permitted"]);
        }
        // renamed: its digest no longer matches, so it is refused before that
        refused(
            run(&t, &who, json!([upd(&t, &p, json!({"name":"orient-2"}))])),
            &[],
        );
        refused(
            run(
                &t,
                &who,
                json!([{"op":"void","id":p,"expected_version":ver(&t,&p)}]),
            ),
            &["not_permitted"],
        );
    }
    // the owner cannot rewrite it in place either: a change is a new version
    refused(
        run(
            &t,
            &owner(&t),
            json!([upd(&t, &p, json!({"files":files,"digest":digest}))]),
        ),
        &["RC-032"],
    );
    // a ticket that links to it, a comment on it: served unchanged
    let c = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"task","fields":{"subject":"use orient"}}]),
    ));
    let ticket = flynnos_items::ids::display(c.created[0].0);
    ok(run(
        &t,
        &agent(),
        json!([{"op":"link","from":ticket,"type":"relates","to":p}]),
    ));
    let n = id(&t, &p);
    assert!(matches!(
        t.comment(&agent(), n, "please change step 2", &key()),
        Ok(Done::Applied(_))
    ));
    let after = served(&t, "orient").unwrap();
    assert_eq!(after.digest, before.digest);
    assert_eq!(after.files, before.files);
    assert_eq!(after.id, before.id);
}

#[test]
fn a_new_version_goes_live_only_on_confirm_and_old_digests_stay_pinned() {
    let t = boot();
    let v1 = live(&t, "orient", "");
    let d1 = field(&t, &v1, "digest").as_str().unwrap().to_owned();
    let v2 = propose(&t, "orient", "Better.", json!(["build"]));
    assert_eq!(field(&t, &v2, "version"), json!(2));
    let d2 = field(&t, &v2, "digest").as_str().unwrap().to_owned();
    assert_ne!(d1, d2);
    // until the owner confirms v2, v1 is served
    assert_eq!(served(&t, "orient").unwrap().digest, d1);
    // a pin of a proposal is not served
    let none = t
        .reader()
        .read(|v, _| procedure::lookup(v, "orient", Some(&d2)));
    assert_eq!(none.unwrap_err(), Miss::NoSuchDigest);
    confirm(&t, &v2);
    assert_eq!(served(&t, "orient").unwrap().digest, d2);
    // v1 by its digest: still there, not current
    let old = t
        .reader()
        .read(|v, _| procedure::lookup(v, "orient", Some(&d1)))
        .unwrap();
    assert_eq!(old.id, id(&t, &v1));
    assert!(!old.current);
    // the owner retires v1, naming the version that replaced it
    refused(
        run(&t, &agent(), json!([{"op":"retire","id":v1,"by":v2}])),
        &["not_permitted"],
    );
    refused(
        run(
            &t,
            &owner(&t),
            json!([{"op":"retire","id":v1,"by":"nonsense"}]),
        ),
        &["by is"],
    );
    // `by` names something real: a newer version of this procedure or a
    // decision that exists
    let other = live(&t, "other", "");
    for by in [v1.as_str(), other.as_str(), "F-999", "PRC-999"] {
        refused(
            run(&t, &owner(&t), json!([{"op":"retire","id":v1,"by":by}])),
            &["not_found"],
        );
    }
    // a proposal is not retired (it is voided)
    let v3 = propose(&t, "orient", "Third.", json!([]));
    let f = decision(&t);
    refused(
        run(&t, &owner(&t), json!([{"op":"retire","id":v3,"by":f}])),
        &["not live"],
    );
    ok(run(
        &t,
        &owner(&t),
        json!([{"op":"retire","id":v1,"by":v2}]),
    ));
    assert_eq!(field(&t, &v1, "state"), json!("retired"));
    let pinned = t
        .reader()
        .read(|v, _| procedure::lookup(v, "orient", Some(&d1)))
        .unwrap();
    assert_eq!(pinned.state, "retired");
    assert_eq!(served(&t, "orient").unwrap().digest, d2);
    // retiring the live one leaves nothing current
    ok(run(&t, &owner(&t), json!([{"op":"retire","id":v2,"by":f}])));
    assert_eq!(served(&t, "orient").unwrap_err(), Miss::NotLive);
}

#[test]
fn live_and_retired_procedures_are_the_owners() {
    let t = boot();
    let v1 = live(&t, "orient", "");
    let f = decision(&t);
    ok(run(&t, &owner(&t), json!([{"op":"retire","id":v1,"by":f}])));
    let pin = field(&t, &v1, "digest");
    for who in [agent(), human(), connector(), importer()] {
        // a retired one is not pulled back to proposed (then rewritten
        // under the owner's old hash), nor relabelled
        for set in [
            json!({"state":"proposed"}),
            json!({"state":"live"}),
            json!({"confirm_note":"the owner said so"}),
            json!({"retired_by":"F-1"}),
            json!({"tags":["x"]}),
        ] {
            refused(run(&t, &who, json!([upd(&t, &v1, set)])), &[]);
        }
    }
    // an agent's write to a field the owner never set is refused by RC-036
    // itself (other rules may be listed beside it)
    for who in [agent(), human()] {
        for set in [
            json!({"confirm_note":"the owner said so"}),
            json!({"tags":["x"]}),
        ] {
            refused(run(&t, &who, json!([upd(&t, &v1, set)])), &["RC-036"]);
        }
    }
    // the owner does not bring a retired one back either: a new version is
    refused(
        run(
            &t,
            &owner(&t),
            json!([upd(&t, &v1, json!({"state":"live"}))]),
        ),
        &["RC-036"],
    );
    refused(
        run(
            &t,
            &owner(&t),
            json!([upd(&t, &v1, json!({"state":"proposed"}))]),
        ),
        &["RC-036"],
    );
    // on a live one: notes and tags are the owner's too; he only retires it
    let v2 = live(&t, "orient", "Second.");
    for who in [agent(), human()] {
        for set in [
            json!({"confirm_note":"x"}),
            json!({"tags":["x"]}),
            json!({"retired_by":"F-1"}),
        ] {
            refused(run(&t, &who, json!([upd(&t, &v2, set)])), &["RC-036"]);
        }
    }
    refused(
        run(
            &t,
            &owner(&t),
            json!([upd(&t, &v2, json!({"state":"proposed"}))]),
        ),
        &["RC-036"],
    );
    ok(run(
        &t,
        &owner(&t),
        json!([upd(&t, &v2, json!({"confirm_note":"read it twice"}))]),
    ));
    assert_eq!(field(&t, &v1, "state"), json!("retired"));
    assert_eq!(field(&t, &v1, "digest"), pin);
    assert_eq!(served(&t, "orient").unwrap().id, id(&t, &v2));
}

#[test]
fn proposed_by_and_confirmed_by_say_what_the_ledger_says() {
    let t = boot();
    let p = propose(&t, "orient", "", json!([]));
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &p, json!({"proposed_by":"desk-a"}))]),
        ),
        &["RC-034"],
    );
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &p, json!({"confirmed_by":"owner"}))]),
        ),
        &["RC-034"],
    );
    // a proposed procedure may still be cleaned up by an agent (its digest
    // follows the focus)
    let files = field(&t, &p, "files");
    ok(run(
        &t,
        &agent(),
        json!([upd(
            &t,
            &p,
            json!({"focus_on":["bug"],"digest":dg("orient", 1, &["bug"], &files)})
        )]),
    ));
}

#[test]
fn the_brief_names_the_procedure_for_the_focus_work() {
    let t = boot();
    let a = propose(&t, "work-ticket", "", json!(["build"]));
    let b = propose(&t, "power-change", "", json!(["tag:power"]));
    let c = propose(&t, "never-live", "", json!(["build"]));
    let (da, db) = (field(&t, &a, "digest"), field(&t, &b, "digest"));
    ok(run(
        &t,
        &owner(&t),
        json!([{"op":"confirm","id":a,"digest":da},{"op":"confirm","id":b,"digest":db}]),
    ));
    let _ = c;
    let mk = |kind: &str, tags: Value| {
        let c = ok(run(
            &t,
            &agent(),
            json!([{"op":"create","kind":kind,"fields":{"subject":"synthetic work","tags":tags}}]),
        ));
        c.created[0].0
    };
    let build = mk("build", json!(["solar"]));
    let task = mk("task", json!(["power"]));
    let chore = mk("chore", json!(["garden"]));
    let names = |n: u64| -> Vec<String> {
        t.reader().read(|v, _| {
            procedure::for_focus(v, &v.items[&n])
                .into_iter()
                .map(|s| s.name)
                .collect()
        })
    };
    assert_eq!(names(build), vec!["work-ticket"]);
    assert_eq!(names(task), vec!["power-change"]);
    assert!(names(chore).is_empty());
}

#[test]
fn an_edit_outside_the_digest_after_the_confirm_read_is_refused_at_apply() {
    // the edit lands inside the plan (after the confirm handler read the
    // record, before the planner reads), or between plan and apply
    for inside_plan in [true, false] {
        let t = Rc::new(boot());
        let p = propose(&t, "work-ticket", "", json!(["build"]));
        let who = owner(&t);
        let digest = field(&t, &p, "digest");
        let confirm = json!([{"op":"confirm","id":p,"digest":digest}]);
        // tags are not in the digest, and confirm does not write them
        let edit = {
            let (t, p) = (t.clone(), p.clone());
            move || {
                let set = json!({"tags":["later"]});
                ok(run(&t, &agent(), json!([upd(&t, &p, set)])));
            }
        };
        let plan = if inside_plan {
            BEFORE_PLANNER.set(Some(Box::new(edit)));
            t.plan(&who, &confirm, None).expect("the confirm plans")
        } else {
            let plan = t.plan(&who, &confirm, None).expect("the confirm plans");
            edit();
            plan
        };
        assert_eq!(field(&t, &p, "tags"), json!(["later"]));
        assert_eq!(field(&t, &p, "digest"), digest);
        let after_edit = ver(&t, &p);
        let e = match t.apply(&who, plan.n, &key()) {
            Ok(_) => panic!("confirmed a record nobody read ({inside_plan})"),
            Err(e) => fail(e),
        };
        assert!(e.contains("conflict"), "{e}");
        assert!(e.contains("changed since it was read"), "{e}");
        // nothing was written
        assert_eq!(ver(&t, &p), after_edit);
        assert_eq!(field(&t, &p, "state"), json!("proposed"));
        assert_eq!(field(&t, &p, "confirmed_hash"), Value::Null);
    }
}

/// FT-483: nobody but the owner puts words of a yes on a proposed procedure.
#[test]
fn an_agent_cannot_plant_the_owners_words_on_a_proposed_procedure() {
    let t = boot();
    let p = propose(&t, "orient", "", json!([]));
    let plant = json!([upd(&t, &p, json!({"confirm_note":"chat: yes"}))]);
    refused(run(&t, &agent(), plant), &["RC-003"]);
}
