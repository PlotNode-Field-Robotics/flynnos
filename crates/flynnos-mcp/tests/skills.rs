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
    /// The owner's confirm, through the kernel with an owner proof (as
    /// `flynnosd owner confirm` does; never over MCP).
    fn confirm(&self, id: &str) {
        let cli = Principal::cli("owner", "cli:local-root:01");
        let proof = OwnerProof {
            key_id: "owner-key".into(),
            signed: b"cli:local-root:01".to_vec(),
            signature: b"ok".to_vec(),
        };
        let o = self.core.tron.owner(&cli, &proof).unwrap();
        let p = self
            .core
            .tron
            .plan(&o, &json!([{"op":"confirm","id":id}]), None)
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
    let g = t.ok("get", json!({"ids": ["@skill/Work"]}));
    assert!(!g["not_found"].is_null(), "{g}");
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
