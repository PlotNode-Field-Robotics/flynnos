//! Stage 4 (FT-169, FT-172) on the MCP surface: `propose` checks the
//! uploaded `SKILL.md`, `get @skill/<name>` serves only what the owner
//! confirmed (text, files, digest, and a pin), a load is logged, and `brief`
//! names the procedure for the focus work. Every value is synthetic.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::blobs::Uploads;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Done, OwnerProof, OwnerVerifier, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

struct T {
    core: Core<MemStore>,
    dir: PathBuf,
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Verifier;
impl OwnerVerifier for Verifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
    }
}

fn t(tag: &str) -> T {
    let dir = std::env::temp_dir().join(format!("fmskill-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let clock = Arc::new(ManualClock::new(1_800_000_000_000));
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&HomeZone::default()).unwrap(),
        TronConfig {
            owner_verifier: Some(Arc::new(Verifier)),
            exporter: None,
            devices: None,
        },
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let sx = Arc::new(
        Sextant::open(
            Box::new(MemOpStore::new(clock.clone())),
            clock,
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .unwrap(),
    );
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
    .with_uploads(
        Uploads::new(
            dir.join("blobs"),
            &[],
            None,
            flynnos_mcp::blobs::DEFAULT_QUOTA,
        )
        .unwrap(),
    )
    .with_sextant(sx);
    T { core, dir }
}

fn who() -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "desk-a".into(),
            session: "desk-a-conn".into(),
        }),
        door: Door::Local,
        scopes: None,
    }
}

impl T {
    fn call(&self, name: &str, args: Value) -> (Value, bool) {
        let r = self.core.call(name, args.as_object().cloned(), &who());
        (
            r.structured_content.clone().unwrap_or(Value::Null),
            r.is_error.unwrap_or(false),
        )
    }
    fn ok(&self, name: &str, args: Value) -> Value {
        let (sc, err) = self.call(name, args);
        assert!(!err, "{name} failed: {sc}");
        sc
    }
    /// Upload text; the `blob:sha256:<hex>` it is stored as.
    fn upload(&self, text: &str, name: &str, key: &str) -> String {
        let b64 = flynnos_mcp::blobs::base64_encode(text.as_bytes());
        let up = self.ok(
            "upload",
            json!({"files": [{"base64": b64, "filename": name}], "idempotency_key": key}),
        );
        up["data"]["blobs"][0]["blob"].as_str().unwrap().to_owned()
    }
    fn apply(&self, ops: Value, key: &str) -> Value {
        let p = self.ok("plan", json!({"ops": ops}));
        self.ok(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": key}),
        )
    }
    /// What `sudo flynnosd owner show` prints from (the service's read of
    /// the record and the stored SKILL.md).
    fn show(&self, id: &str) -> Result<Value, String> {
        let r = self.core.tron.reader();
        let schema = r.schema().clone();
        r.read(|v, _| {
            flynnos_mcp::skills::show_procedure(v, &*schema, &self.dir.join("blobs"), id, None)
        })
    }
    /// `owner show PRC-n <path>`.
    fn show_one(&self, id: &str, path: &str) -> Result<Value, String> {
        let r = self.core.tron.reader();
        let schema = r.schema().clone();
        r.read(|v, _| {
            flynnos_mcp::skills::show_procedure(
                v,
                &*schema,
                &self.dir.join("blobs"),
                id,
                Some(path),
            )
        })
    }
    /// A proposal written through the kernel, not the MCP `plan` tool, so
    /// the plan-time file check does not run (what the read side and `show`
    /// must still catch).
    fn propose_direct(&self, skill: &str, reference: &str, n: u32) -> String {
        let s = self.upload(skill, "SKILL.md", &format!("key-ds-{n:05}"));
        let r = self.upload(reference, "notes.md", &format!("key-dr-{n:05}"));
        let a = Principal::mcp("desk-a", "desk-a-direct");
        let ops = json!([{"op":"propose","name":"work-ticket","files":[
            {"path":"SKILL.md","sha256":s},{"path":"references/notes.md","sha256":r}]}]);
        let p = self
            .core
            .tron
            .plan(&a, &ops, None)
            .unwrap_or_else(|r| panic!("{:?}", r.problems));
        match self.core.tron.apply(&a, p.n, &format!("key-direct-{n:05}")) {
            Ok(Done::Applied(x)) => flynnos_items::ids::display(x.committed.created[0].0),
            other => panic!("{other:?}"),
        }
    }
    fn owner(&self) -> Principal {
        let cli = Principal::cli("owner", "cli:local-root:01");
        let proof = OwnerProof {
            key_id: "owner-key".into(),
            signed: b"cli:local-root:01".to_vec(),
            signature: b"ok".to_vec(),
        };
        self.core.tron.owner(&cli, &proof).unwrap()
    }
    /// The owner's confirm, through the kernel with an owner proof (as
    /// `flynnosd owner confirm` does; never over MCP), with the digest he
    /// read from `show`.
    fn confirm(&self, id: &str) {
        let o = self.owner();
        let digest = self.show(id).unwrap()["digest"].clone();
        let p = self
            .core
            .tron
            .plan(&o, &json!([{"op":"confirm","id":id,"digest":digest}]), None)
            .unwrap_or_else(|r| panic!("{:?}", r.problems));
        assert!(matches!(
            self.core.tron.apply(&o, p.n, &format!("key-own-{id}")),
            Ok(Done::Applied(_))
        ));
    }
    fn skill(&self, id: &str) -> Value {
        let g = self.ok("get", json!({"ids": [id], "max_bytes": 100000}));
        assert!(g["not_found"].is_null(), "{g}");
        g["items"][0]["fields"].clone()
    }
}

const SKILL: &str = "---\nname: work-ticket\ndescription: Work one Sea ticket from claim to PR.\n---\n# Work a ticket\n\n1. Claim it.\n2. Build it.\n";

/// Upload a SKILL.md and a reference file and propose them; the new id.
fn propose(t: &T, skill: &str, n: u32) -> String {
    let s = t.upload(skill, "SKILL.md", &format!("key-up-s{n:05}"));
    let r = t.upload(
        &format!("reference {n}"),
        "notes.md",
        &format!("key-up-r{n:05}"),
    );
    let a = t.apply(
        json!([{"op":"propose","name":"work-ticket","focus_on":["task"],"files":[
            {"path":"SKILL.md","sha256":s},{"path":"references/notes.md","sha256":r}]}]),
        &format!("key-prop-{n:05}"),
    );
    a["data"]["created_ids"][0]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| panic!("no id in {a}"))
}

#[test]
fn propose_checks_the_skill_md_front_matter() {
    let t = t("front");
    for (i, (text, want)) in [
        ("# no front matter\n", "front matter"),
        ("---\nname: other-name\ndescription: d\n---\n", "other-name"),
        ("---\nname: work-ticket\n---\n", "description"),
    ]
    .into_iter()
    .enumerate()
    {
        let s = t.upload(text, "SKILL.md", &format!("key-bad-{i:05}"));
        let (sc, err) = t.call(
            "plan",
            json!({"ops": [{"op":"propose","name":"work-ticket","files":[{"path":"SKILL.md","sha256":s}]}]}),
        );
        assert!(err, "{sc}");
        assert!(sc.to_string().contains(want), "{want}: {sc}");
    }
}

#[test]
fn get_skill_serves_only_what_the_owner_confirmed() {
    let t = t("serve");
    let p = propose(&t, SKILL, 1);
    assert!(p.starts_with("PRC-"), "{p}");
    // proposed: named, not served
    let f = t.skill("@skill/work-ticket");
    assert_eq!(f["served"], false, "{f}");
    let f = t.skill("@skill/no-such-thing");
    assert_eq!(f["served"], false);
    // an agent's confirm over MCP is refused
    let (sc, err) = t.call("plan", json!({"ops": [{"op":"confirm","id":p}]}));
    assert!(err, "{sc}");
    assert!(sc.to_string().contains("not_permitted"), "{sc}");
    // the owner's confirm without the digest he read is refused
    let r = t
        .core
        .tron
        .plan(&t.owner(), &json!([{"op":"confirm","id":p}]), None);
    let Err(r) = r else {
        panic!("a confirm without the digest was planned")
    };
    let e = format!("{:?}", r.problems);
    assert!(e.contains("needs digest"), "{e}");
    t.confirm(&p);
    let f = t.skill("@skill/work-ticket");
    assert_eq!(f["served"], true, "{f}");
    assert_eq!(f["skill_md"], SKILL);
    assert_eq!(f["description"], "Work one Sea ticket from claim to PR.");
    assert_eq!(f["version"], 1);
    assert_eq!(f["current"], true);
    assert_eq!(f["record"]["id"], p.as_str());
    let digest = f["digest"].as_str().unwrap().to_owned();
    assert!(digest.starts_with("sha256:"), "{digest}");
    let files = f["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert!(
        files[1]["uri"]
            .as_str()
            .unwrap()
            .starts_with("flynn://blob/sha256:")
    );
    // the pinned read, and a digest nobody confirmed
    let pin = f["pin"].as_str().unwrap().to_owned();
    assert_eq!(pin, format!("@skill/work-ticket@{digest}"));
    assert_eq!(t.skill(&pin)["digest"], digest.as_str());
    let other = format!("@skill/work-ticket@sha256:{}", "0".repeat(64));
    assert_eq!(t.skill(&other)["served"], false);
    // the list
    let l = t.skill("@skill");
    assert_eq!(l["procedures"][0]["name"], "work-ticket");
    assert_eq!(l["procedures"][0]["digest"], digest.as_str());
    // a malformed id is not a skill
    let (g, err) = t.call("get", json!({"ids": ["@skill/Work"]}));
    assert!(err, "{g}");
    assert_eq!(g["error"]["not_found"], json!(["@skill/Work"]), "{g}");
    // a load is on the log feed
    let tail = t.core.logs.tail(&iotower::Filter::default(), None, 200);
    assert!(
        tail.entries.iter().any(|e| e.message == "procedure loaded"),
        "no load line"
    );
}

#[test]
fn a_new_version_is_served_after_its_confirm_and_the_old_stays_pinned() {
    let t = t("versions");
    let v1 = propose(&t, SKILL, 1);
    t.confirm(&v1);
    let d1 = t.skill("@skill/work-ticket")["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    let v2 = propose(&t, &format!("{SKILL}3. Open the PR.\n"), 2);
    assert_eq!(t.skill("@skill/work-ticket")["digest"], d1.as_str());
    t.confirm(&v2);
    let now = t.skill("@skill/work-ticket");
    assert_eq!(now["version"], 2);
    assert_ne!(now["digest"], d1.as_str());
    let old = t.skill(&format!("@skill/work-ticket@{d1}"));
    assert_eq!(old["served"], true);
    assert_eq!(old["current"], false);
    assert_eq!(old["version"], 1);
}

#[test]
fn brief_names_the_procedure_for_the_focus_work() {
    let t = t("brief");
    let p = propose(&t, SKILL, 1);
    t.apply(
        json!([{"op":"create","kind":"task","fields":{"subject":"synthetic task"}},
               {"op":"create","kind":"chore","fields":{"subject":"synthetic chore"}}]),
        "key-tickets-01",
    );
    // proposed only: nothing named
    let b = t.ok("brief", json!({"focus": "FT-1"}));
    assert!(b["focus"]["procedures"].is_null(), "{}", b["focus"]);
    t.confirm(&p);
    let b = t.ok("brief", json!({"focus": "FT-1"}));
    assert_eq!(b["focus"]["procedures"][0]["name"], "work-ticket");
    assert_eq!(b["focus"]["procedures"][0]["get"], "@skill/work-ticket");
    // a chore is not the procedure's focus
    let b = t.ok("brief", json!({"focus": "FT-2"}));
    assert!(b["focus"]["procedures"].is_null(), "{}", b["focus"]);
}

#[test]
fn owner_show_prints_what_the_owner_confirms() {
    let t = t("show");
    let tools = "---\nname: work-ticket\ndescription: d\nallowed-tools: Bash(rm:*)\nlicense: MIT\n---\n# body\n";
    let p = propose(&t, tools, 1);
    let s = t.show(&p).unwrap();
    assert_eq!(s["state"], "proposed");
    assert_eq!(s["name"], "work-ticket");
    assert_eq!(s["version"], 1);
    assert_eq!(s["focus_on"], json!(["task"]));
    // every file, SKILL.md first, text in full
    assert_eq!(s["files"][0]["path"], "SKILL.md");
    assert_eq!(s["files"][0]["text"], tools);
    assert_eq!(s["files"][1]["path"], "references/notes.md");
    assert_eq!(s["files"][1]["text"], "reference 1");
    assert_eq!(s["files"][1]["kind"], "text");
    assert_eq!(s["front_matter"]["allowed_tools"], true, "{s}");
    assert_eq!(
        s["front_matter"]["other_keys"],
        json!(["allowed-tools", "license"])
    );
    assert_eq!(s["digest_matches_record"], true);
    assert_eq!(s["files"].as_array().unwrap().len(), 2);
    assert_eq!(s["files"][0]["size"], tools.len());
    // the digest shown is the one confirm takes
    t.confirm(&p);
    assert_eq!(t.show(&p).unwrap()["state"], "live");
    let f = t.skill("@skill/work-ticket");
    assert_eq!(f["digest"], s["digest"]);
    // one file by its path; the others are listed
    let one = t.show_one(&p, "references/notes.md").unwrap();
    assert_eq!(one["files"][1]["text"], "reference 1");
    assert_eq!(one["files"][0]["text"], tools);
    assert!(t.show_one(&p, "nope.md").is_err());
    // not a procedure
    assert!(t.show("FT-1").is_err());
    assert!(t.show("PRC-99").is_err());
}

#[test]
fn hidden_characters_and_quoted_keys_are_refused_at_plan() {
    let t = t("hidden");
    for (i, (skill, reference, want)) in [
        (SKILL.to_owned(), "step \u{200B}two".to_owned(), "<U+200B>"),
        (
            SKILL.to_owned(),
            "tag \u{E0041}\u{E0042}".to_owned(),
            "<U+E0041>",
        ),
        (
            format!("{SKILL}\u{202E}gnp.exe\n"),
            "plain".to_owned(),
            "<U+202E>",
        ),
        (
            "---\nname: work-ticket\ndescription: d\n\"allowed-tools\": Bash\n---\n".to_owned(),
            "plain".to_owned(),
            "plain lowercase",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let sk = t.upload(&skill, "SKILL.md", &format!("key-hk-{i:05}"));
        let r = t.upload(&reference, "notes.md", &format!("key-hr-{i:05}"));
        let (sc, err) = t.call(
            "plan",
            json!({"ops": [{"op":"propose","name":"work-ticket","files":[
                {"path":"SKILL.md","sha256":sk},{"path":"references/notes.md","sha256":r}]}]}),
        );
        assert!(err, "{sc}");
        assert!(sc.to_string().contains(want), "{want}: {sc}");
    }
}

#[test]
fn what_slips_past_plan_is_shown_loudly_and_never_served() {
    let t = t("direct");
    // a reference file with a hidden character, written past the MCP check
    let p = t.propose_direct(SKILL, "do \u{2066}this\u{2069}", 1);
    let s = t.show(&p).unwrap();
    let notes = &s["files"][1];
    assert!(
        notes["problem"].as_str().unwrap().contains("<U+2066>"),
        "{s}"
    );
    // showing another file alone still flags it, without printing it
    let one = t.show_one(&p, "SKILL.md").unwrap();
    let notes = &one["files"][1];
    assert_eq!(notes["kind"], "listed", "{one}");
    assert_eq!(notes["hidden"], true, "{one}");
    assert!(notes["text"].is_null(), "{one}");
    assert!(one["files"][0]["hidden"].is_null(), "{one}");
    t.confirm(&p);
    let f = t.skill("@skill/work-ticket");
    assert_eq!(f["served"], false, "{f}");
    assert!(f["reason"].as_str().unwrap().contains("<U+2066>"), "{f}");
    // a SKILL.md naming another procedure: show says so
    let other = "---\nname: other-name\ndescription: d\n---\n";
    let q = t.propose_direct(other, "plain", 2);
    let s = t.show(&q).unwrap();
    assert_eq!(s["front_matter"]["ok"], false, "{s}");
    assert!(
        s["front_matter"]["error"]
            .as_str()
            .unwrap()
            .contains("other-name"),
        "{s}"
    );
}

#[test]
fn every_write_of_procedure_files_has_its_skill_md_checked() {
    let t = t("writes");
    let bad = t.upload("# no front matter\n", "SKILL.md", "key-bad-00001");
    let hex = bad.trim_start_matches("blob:sha256:").to_owned();
    let files = json!([{"path":"SKILL.md","sha256":hex,"size":18}]);
    let create = json!({"op":"create","kind":"procedure","fields":
        {"name":"work-ticket","version":1,"files":files,"digest":format!("sha256:{}", "0".repeat(64))}});
    for ops in [
        json!([create.clone()]),
        json!([{"op":"for_each","values":["a"],"template":create}]),
    ] {
        let (sc, err) = t.call("plan", json!({"ops": ops}));
        assert!(err, "{sc}");
        assert!(sc.to_string().contains("front matter"), "{sc}");
    }
    // an update that swaps the files of a proposal is checked too, with the
    // record's own name
    let p = propose(&t, SKILL, 2);
    let (sc, err) = t.call(
        "plan",
        json!({"ops": [{"op":"update","id":p,"expected_version":"v:1","set":{"files":files}}]}),
    );
    assert!(err, "{sc}");
    assert!(sc.to_string().contains("front matter"), "{sc}");
    let other = t.upload(
        "---\nname: other-name\ndescription: d\n---\n",
        "SKILL.md",
        "key-oth-00001",
    );
    let (sc, err) = t.call(
        "plan",
        json!({"ops": [{"op":"update","id":p,"expected_version":"v:1","set":{"files":[
            {"path":"SKILL.md","sha256":other.trim_start_matches("blob:sha256:")}]}}]}),
    );
    assert!(err, "{sc}");
    assert!(sc.to_string().contains("other-name"), "{sc}");
}

#[test]
fn a_skill_md_over_the_cap_is_refused_before_it_is_read() {
    let t = t("cap");
    let big = format!(
        "---\nname: work-ticket\ndescription: d\n---\n{}",
        "x".repeat(flynnos_records::procedure::MAX_SKILL_MD as usize)
    );
    let s = t.upload(&big, "SKILL.md", "key-big-00001");
    let (sc, err) = t.call(
        "plan",
        json!({"ops": [{"op":"propose","name":"work-ticket","files":[{"path":"SKILL.md","sha256":s}]}]}),
    );
    assert!(err, "{sc}");
    assert!(
        sc.to_string()
            .contains(&flynnos_records::procedure::MAX_SKILL_MD.to_string()),
        "{sc}"
    );
}

#[test]
fn every_file_is_text_whatever_its_name() {
    let t = t("text-only");
    let s = t.upload(SKILL, "SKILL.md", "key-ts-00001");
    // bytes that are not UTF-8, under a name that is not .md
    let b64 = flynnos_mcp::blobs::base64_encode(&[0x89, b'P', b'N', b'G', 0xff, 0xfe, 0x00]);
    let up = t.ok(
        "upload",
        json!({"files": [{"base64": b64, "filename": "img.png"}], "idempotency_key": "key-tb-00001"}),
    );
    let png = up["data"]["blobs"][0]["blob"].as_str().unwrap().to_owned();
    let (sc, err) = t.call(
        "plan",
        json!({"ops": [{"op":"propose","name":"work-ticket","files":[
            {"path":"SKILL.md","sha256":s},{"path":"img.png","sha256":png}]}]}),
    );
    assert!(err, "{sc}");
    assert!(sc.to_string().contains("UTF-8"), "{sc}");
    // (over 1 MiB, any name, is refused by the recorded size in files_of:
    // its unit test; an upload that size is over the inline limit)
    // a lone carriage return in a reference file
    let cr = t.upload("safe\rrm -rf /\n", "notes.md", "key-tc-00001");
    let (sc, err) = t.call(
        "plan",
        json!({"ops": [{"op":"propose","name":"work-ticket","files":[
            {"path":"SKILL.md","sha256":s},{"path":"references/notes.md","sha256":cr}]}]}),
    );
    assert!(err, "{sc}");
    assert!(sc.to_string().contains("<U+000D>"), "{sc}");
    // the same plan twice reads nothing new and still answers the same
    let ok = t.upload("plain notes", "notes.md", "key-tp-00001");
    for _ in 0..2 {
        let (sc, err) = t.call(
            "plan",
            json!({"ops": [{"op":"propose","name":"work-ticket","files":[
                {"path":"SKILL.md","sha256":s},{"path":"references/notes.md","sha256":ok}]}]}),
        );
        assert!(!err, "{sc}");
    }
}

#[test]
fn a_changed_procedure_is_a_retraction_for_who_loaded_it() {
    let t = t("retract");
    let v1 = propose(&t, SKILL, 1);
    t.confirm(&v1);
    let first = t.ok("brief", json!({}));
    let s = first["session"].clone();
    assert!(s.is_string(), "{first}");
    // this session loads v1 while it is current
    let g = t.ok("get", json!({"ids": ["@skill/work-ticket"], "session": s}));
    let d1 = g["items"][0]["fields"]["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    // nothing changed: nothing to tell
    let b = t.ok("brief", json!({"session": s}));
    assert!(b["retractions"].as_array().unwrap().is_empty(), "{b}");
    // a new version goes live
    let v2 = propose(&t, &format!("{SKILL}3. Open the PR.\n"), 2);
    t.confirm(&v2);
    let b = t.ok("brief", json!({"session": s}));
    let rows = b["retractions"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{b}");
    assert_eq!(rows[0]["item"], v1.as_str(), "{b}");
    let rid = rows[0]["id"].as_str().unwrap().to_owned();
    assert!(rid.ends_with(&format!(":{v1}")), "{rid}");
    assert!(rows[0].to_string().contains("version 2"), "{b}");
    // the load is on the record, and counted on the list
    let x = t.core.procedure_loads.of_digest(&d1).unwrap();
    assert_eq!(x.loads, 1);
    assert_eq!(x.name, "work-ticket");
    let l = t.ok("get", json!({"ids": ["@skill"]}));
    assert!(
        l["items"][0]["fields"]["procedures"][0]["loads"].is_object(),
        "{l}"
    );
    // acked, it is not told again
    let b = t.ok("brief", json!({"session": s, "reconcile": {"ack": [rid]}}));
    assert_eq!(b["reconcile"]["acked"], json!([rid]), "{b}");
    let b = t.ok("brief", json!({"session": s}));
    assert!(b["retractions"].as_array().unwrap().is_empty(), "{b}");
    // another session that never loaded it is told nothing
    let other = t.ok("brief", json!({}));
    assert!(other["retractions"].as_array().unwrap().is_empty());
    // a pin of the old version is not retracted when the current changes
    let pin = format!("@skill/work-ticket@{d1}");
    t.ok("get", json!({"ids": [pin], "session": other["session"]}));
    let v3 = propose(&t, &format!("{SKILL}4. Close it.\n"), 3);
    t.confirm(&v3);
    let b = t.ok("brief", json!({"session": other["session"]}));
    assert!(b["retractions"].as_array().unwrap().is_empty(), "{b}");
    // the first session loaded v1 only and was told about v2; v3 is
    // another change for it
    let b = t.ok("brief", json!({"session": s}));
    assert_eq!(b["retractions"].as_array().unwrap().len(), 1, "{b}");
}

/// Propose `skill` under `name` (one file) through the MCP tools and have
/// the owner confirm it.
fn confirmed(t: &T, name: &str, skill: &str, n: u32) {
    let s = t.upload(skill, "SKILL.md", &format!("key-cat-s{n:05}"));
    let a = t.apply(
        json!([{"op":"propose","name":name,"files":[{"path":"SKILL.md","sha256":s}]}]),
        &format!("key-cat-p{n:05}"),
    );
    t.confirm(a["data"]["created_ids"][0].as_str().unwrap());
}

fn as_agent(agent: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: agent.into(),
            session: format!("{agent}-conn"),
        }),
        door: Door::Local,
        scopes: None,
    }
}

/// SKILL with its catalogue line.
fn skill_in(cat: &str) -> String {
    SKILL.replacen(
        "\n---\n#",
        &format!("\nmetadata:\n  flynnos-catalogue: {cat}\n---\n#"),
        1,
    )
}

/// FT-171, F-074: `skills/list` shows every key the same menu (the procedures
/// with a catalogue line, whatever its word), a procedure without one is a
/// runbook (listed nowhere, loaded by URI by any key), and every file's sha256 and
/// size is in the manifest and matches what `resources/read` returns.
#[test]
fn skills_are_one_menu_for_every_key_and_runbooks_load_by_uri() {
    let t = t("catalogues");
    let v1 = propose(&t, &skill_in("desk worker"), 1);
    t.confirm(&v1);
    confirmed(
        &t,
        "fix-ci",
        "---\nname: fix-ci\ndescription: Fix a red CI run.\nmetadata:\n  flynnos-catalogue: worker\n---\n# Fix CI\n",
        2,
    );
    // no catalogue line: a runbook
    let oil = "---\nname: oil-change\ndescription: Change the generator oil.\n---\n# Oil\n";
    confirmed(&t, "oil-change", oil, 3);
    let names = |agent: &str| -> Vec<String> {
        t.core
            .skills_list(&as_agent(agent))
            .into_iter()
            .map(|e| e.name)
            .collect()
    };
    // one menu for every key: any catalogue word lists the procedure
    let menu = ["fix-ci", "work-ticket"];
    for agent in [
        "desk-a",
        "desk-b",
        "code",
        "hook",
        "runner",
        "phone",
        "remote-claude",
        "someone-else",
    ] {
        assert_eq!(names(agent), menu, "{agent}");
    }
    assert_eq!(names("someone-else"), names("desk-a"));
    // and every key loads by name and by URI, runbooks too
    for agent in ["phone", "remote-claude", "someone-else"] {
        let w = as_agent(agent);
        assert!(t.core.skills_get("work-ticket", &w).is_ok(), "{agent}");
        assert!(t.core.skills_get("oil-change", &w).is_ok(), "{agent}");
        assert!(
            t.core
                .read_skill_file("skill://work-ticket/SKILL.md", &w)
                .is_ok(),
            "{agent}"
        );
    }
    // a runbook loads by its URI for any key, and is a load
    let desk = as_agent("desk-a");
    let e = t.core.skills_get("oil-change", &desk).unwrap();
    assert!(e.catalogues.is_empty());
    let (_, bytes) = t
        .core
        .read_skill_file("skill://oil-change/SKILL.md", &desk)
        .unwrap();
    assert_eq!(bytes, oil.as_bytes());
    let list = t.ok("get", json!({"ids": ["@skill"]}));
    let row = list["items"][0]["fields"]["procedures"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "oil-change")
        .unwrap()
        .clone();
    assert!(row["loads"]["loads"].as_u64().unwrap() >= 1, "{row}");
    // owner show says the effective catalogue
    assert_eq!(
        t.show(&v1).unwrap()["front_matter"]["catalogue"],
        "desk worker"
    );
    // the manifest matches the bytes, file by file
    let w = t.core.skills_get("work-ticket", &desk).unwrap();
    assert_eq!(w.description, "Work one Sea ticket from claim to PR.");
    assert_eq!(w.files.len(), 2);
    for f in &w.files {
        let uri = flynnos_mcp::skills::skill_uri("work-ticket", &f.path);
        let (_, b) = t.core.read_skill_file(&uri, &desk).unwrap();
        assert_eq!(b.len() as u64, f.size, "{uri}");
        let hex: String = disc_sha256::sha256(&b)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect();
        assert_eq!(hex, f.sha256, "{uri}");
    }
    // nothing else answers
    for uri in [
        "skill://work-ticket/references/other.md",
        "skill://nope/SKILL.md",
        "skill://work-ticket/../SKILL.md",
        "flynn://work-ticket/SKILL.md",
    ] {
        assert!(t.core.read_skill_file(uri, &desk).is_err(), "{uri}");
    }
    assert!(t.core.skills_get("nope", &desk).is_err());
}

/// A load through `skills/get` (no session handle) reaches the sessions of
/// that connection: their next `brief` is told when the version changes.
#[test]
fn a_skills_get_load_is_retracted_on_the_connection_session() {
    let t = t("conn-loads");
    let v1 = propose(&t, &skill_in("desk"), 1);
    t.confirm(&v1);
    // a session minted on desk-a's connection
    let s = t.ok("brief", json!({}))["session"].clone();
    t.core
        .skills_get("work-ticket", &as_agent("desk-a"))
        .unwrap();
    let v2 = propose(&t, &format!("{}3. Open the PR.\n", skill_in("desk")), 2);
    t.confirm(&v2);
    let b = t.ok("brief", json!({"session": s}));
    let rows = b["retractions"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{b}");
    assert_eq!(rows[0]["item"], v1.as_str(), "{b}");
}

/// One JSON-RPC request over the wire and its response.
async fn wire_req<W, R>(
    wr: &mut W,
    lines: &mut tokio::io::Lines<R>,
    id: u64,
    method: &str,
    params: Value,
) -> Value
where
    W: tokio::io::AsyncWrite + Unpin,
    R: tokio::io::AsyncBufRead + Unpin,
{
    use tokio::io::AsyncWriteExt;
    let line = format!(
        "{}\n",
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
    );
    wr.write_all(line.as_bytes()).await.unwrap();
    wr.flush().await.unwrap();
    loop {
        let l = lines.next_line().await.unwrap().expect("closed");
        let v: Value = serde_json::from_str(&l).unwrap();
        if v["id"] == json!(id) {
            return v;
        }
    }
}

/// FT-171 on the wire (MCP 2026-07-28 framing over the real rmcp handler):
/// `skills/list`, a successful `skills/get`, and `resources/read` of the
/// `skill://` files, whose bytes match the manifest's digest and size.
#[test]
fn skills_get_and_skill_reads_over_the_wire() {
    let t = t("wire");
    let v1 = propose(&t, &skill_in("desk"), 1);
    t.confirm(&v1);
    let core = t.core.for_client(Config {
        read_only: false,
        human: false,
        default_actor: Some(Actor {
            agent: "desk-a".into(),
            session: "desk-a-conn".into(),
        }),
        time_zone: HomeZone::default(),
    });
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async move {
        use rmcp::ServiceExt;
        use tokio::io::AsyncBufReadExt;
        let (client, server) = tokio::io::duplex(1 << 20);
        let srv = flynnos_mcp::FlynnServer {
            core: Arc::new(core),
        };
        tokio::spawn(async move {
            if let Ok(s) = srv.serve(server).await {
                let _ = s.waiting().await;
            }
        });
        let (rd, mut wr) = tokio::io::split(client);
        let mut lines = tokio::io::BufReader::new(rd).lines();
        let meta = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "t", "version": "1"},
            "io.modelcontextprotocol/clientCapabilities": {},
        });
        let l = wire_req(
            &mut wr,
            &mut lines,
            1,
            "skills/list",
            json!({"_meta": meta}),
        )
        .await;
        let skills = l["result"]["skills"]
            .as_array()
            .unwrap_or_else(|| panic!("{l}"));
        assert_eq!(skills.len(), 1, "{l}");
        assert_eq!(skills[0]["uri"], "skill://work-ticket/SKILL.md", "{l}");
        let g = wire_req(
            &mut wr,
            &mut lines,
            2,
            "skills/get",
            json!({"uri": "skill://work-ticket/SKILL.md", "_meta": meta}),
        )
        .await;
        let sk = &g["result"]["skill"];
        assert_eq!(sk["frontmatter"]["name"], "work-ticket", "{g}");
        assert!(sk["_meta"]["io.flynnos/digest"].is_string(), "{g}");
        let files = sk["resources"].as_array().unwrap_or_else(|| panic!("{g}"));
        assert_eq!(files.len(), 2, "{g}");
        for (i, f) in files.iter().enumerate() {
            let uri = f["uri"].as_str().unwrap();
            let r = wire_req(
                &mut wr,
                &mut lines,
                10 + i as u64,
                "resources/read",
                json!({"uri": uri, "_meta": meta}),
            )
            .await;
            let text = r["result"]["contents"][0]["text"]
                .as_str()
                .unwrap_or_else(|| panic!("{r}"));
            assert_eq!(text.len() as u64, f["size"].as_u64().unwrap(), "{uri}");
            let hex: String = disc_sha256::sha256(text.as_bytes())
                .iter()
                .map(|x| format!("{x:02x}"))
                .collect();
            assert_eq!(f["digest"], format!("sha256:{hex}"), "{uri}");
        }
        let skill_md = wire_req(
            &mut wr,
            &mut lines,
            20,
            "resources/read",
            json!({"uri": "skill://work-ticket/SKILL.md", "_meta": meta}),
        )
        .await;
        assert_eq!(
            skill_md["result"]["contents"][0]["text"],
            skill_in("desk"),
            "{skill_md}"
        );
    });
}

/// A `skills/get` load is recorded on the other sessions of the connection
/// as inferred: it never counts as that session having loaded the current
/// version itself, so it never hides its retraction for the old one.
#[test]
fn a_load_inferred_from_the_connection_does_not_hide_a_retraction() {
    let t = t("inferred");
    let v1 = propose(&t, &skill_in("desk"), 1);
    t.confirm(&v1);
    // two sessions on desk-a's connection; B loads v1 itself
    let a = t.ok("brief", json!({}))["session"].clone();
    let b = t.ok("brief", json!({}))["session"].clone();
    assert_ne!(a, b);
    t.ok("get", json!({"ids": ["@skill/work-ticket"], "session": b}));
    let v2 = propose(&t, &format!("{}3. Open the PR.\n", skill_in("desk")), 2);
    t.confirm(&v2);
    // a skills/get of v2 on the connection (no handle)
    t.core
        .skills_get("work-ticket", &as_agent("desk-a"))
        .unwrap();
    let rows = t.ok("brief", json!({"session": b}))["retractions"].clone();
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["item"], v1.as_str());
    // A never loaded v1: nothing for it
    let ra = t.ok("brief", json!({"session": a}))["retractions"].clone();
    assert!(ra.as_array().unwrap().is_empty(), "{ra}");
}
