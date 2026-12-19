//! Shared helpers for the flynnos-mcp integration tests (FT-363, FT-402).
//!
//! Each test binary includes this with `mod common;` and uses a part of it,
//! hence the `dead_code` allowance.
#![allow(dead_code)]

use disc_store_file::MemStore;
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::Door;
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::sync::Arc;

/// A core over an in-memory store and `schema`, clock at 10_000_000 ms.
pub fn core_of(schema: TestSchema) -> Core<MemStore> {
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(schema)),
        TronConfig::default(),
        Arc::new(ManualClock::new(10_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
}

/// The test schema with the `capture` op and a `related` Ref field (to `FT-n`).
pub fn rich_schema() -> TestSchema {
    TestSchema::default()
        .with_capture()
        .with_ref_field("related", &["FT"])
}

/// An agent on the local door, `n-conn` its connection.
pub fn agent(n: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: n.into(),
            session: format!("{n}-conn"),
        }),
        door: Door::Local,
        scopes: None,
    }
}

/// One call as the tool layer sees it.
#[derive(Clone, Debug)]
pub struct Call {
    pub tool: String,
    pub args: Value,
    pub result: Value,
    pub is_error: bool,
}

/// A door a test talks through: it calls a core as one agent and records every
/// call and result, so a test can assert on what went over the door.
pub struct RecordingDoor<'a> {
    pub core: &'a Core<MemStore>,
    pub who: Ident,
    calls: RefCell<Vec<Call>>,
}

impl<'a> RecordingDoor<'a> {
    pub fn new(core: &'a Core<MemStore>, who: Ident) -> Self {
        RecordingDoor {
            core,
            who,
            calls: RefCell::new(Vec::new()),
        }
    }

    /// Calls `tool`, records it, returns `(structured result, is_error)`.
    pub fn call(&self, tool: &str, args: Value) -> (Value, bool) {
        let r = self.core.call(tool, args.as_object().cloned(), &self.who);
        let result = r.structured_content.clone().unwrap_or(Value::Null);
        let is_error = r.is_error.unwrap_or(false);
        self.calls.borrow_mut().push(Call {
            tool: tool.into(),
            args,
            result: result.clone(),
            is_error,
        });
        (result, is_error)
    }

    /// Like `call`, but the call must not be an error.
    pub fn ok(&self, tool: &str, args: Value) -> Value {
        let (sc, err) = self.call(tool, args);
        assert!(!err, "{tool} failed: {sc}");
        sc
    }

    /// Every call so far, oldest first.
    pub fn calls(&self) -> Vec<Call> {
        self.calls.borrow().clone()
    }

    /// The names of the tools called so far, oldest first.
    pub fn tools(&self) -> Vec<String> {
        self.calls.borrow().iter().map(|c| c.tool.clone()).collect()
    }

    /// A quick capture (needs a schema with `with_capture`); returns its id.
    /// The test schema's capture kind takes its text as `title`; for a schema
    /// whose capture names the field differently (the tickets plugin uses
    /// `subject`) use `capture_with`.
    pub fn capture(&self, subject: &str, key: &str) -> String {
        self.capture_with("title", subject, key)
    }

    /// Like `capture`, but the text goes in the field called `field`.
    pub fn capture_with(&self, field: &str, text: &str, key: &str) -> String {
        let r = self.ok(
            "apply",
            json!({"ops":[{"op":"capture", field: text}],"idempotency_key":key}),
        );
        first_created(&r)
    }

    /// Creates one item by plan then apply; returns its id.
    pub fn make_item(&self, kind: &str, fields: Value, key: &str) -> String {
        let plan = self.ok(
            "plan",
            json!({"ops":[{"op":"create","kind":kind,"fields":fields}]}),
        );
        let r = self.ok(
            "apply",
            json!({"plan_id":plan["plan_id"],"idempotency_key":key}),
        );
        first_created(&r)
    }
}

/// The first id an apply result created.
pub fn first_created(apply_result: &Value) -> String {
    apply_result["data"]["created_ids"][0]
        .as_str()
        .unwrap_or_else(|| panic!("no created id in {apply_result}"))
        .to_owned()
}

/// Flynn's yes to a waiting device, as the Portal makes it behind his passkey
/// (FT-1023: a chat's accept is refused, so a test makes a device ready this
/// way). `want` is a name or an id; `replaces` for the same device set up
/// again.
pub fn flynn_accepts(core: &Core<MemStore>, want: &str, replaces: Option<&str>) {
    let ops = core
        .tron
        .reader()
        .read(|v, _| flynnos_tron::device_accept::accept_ops(v, want, replaces))
        .unwrap_or_else(|e| panic!("an accept of {want}: {e:?}"))
        .1;
    let me = flynnos_tron::principal::Principal::web_owner("flynn", "portal:1", "pk-synthetic");
    let plan = core.tron.plan(&me, &ops, None).expect("Flynn's plan");
    core.tron
        .apply(&me, plan.n, &format!("k-flynn-accepts-{want}-{}", plan.n))
        .expect("Flynn's apply");
}
