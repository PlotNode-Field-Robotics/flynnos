//! The Portal's "Now" board: `GET /api/v1/now` over the store.
//!
//! The board is the one `get @now` gives (`flynnos_mcp::now::board`), so
//! there is no second meaning of "waiting" or "red" here. This file only cuts
//! it to what a signed-in person may be shown, by the same allowlist as the
//! work overview: a row whose item is a hidden kind (people, RL-53), voided,
//! unknown or has no title the kind does not mark sensitive is left out and
//! taken off the "waiting on you" numbers. A row's title is read again from
//! the store, never passed through. Only the fields of the board's shape are
//! copied, hidden items named by a wait or a hold are dropped, and person ids
//! are taken out of every text.

use crate::daemon::Runtime;
use crate::portal_find::{HIDDEN_KINDS, TITLE_FIELDS, clip, plain_str};
use flynnos_items::ids::{make_id, scrub_person_ids};
use flynnos_items::model::View;
use flynnos_items::schema::Schema;
use flynnos_mcp::Core;
use flynnos_portal_api::NowSource;
use serde_json::{Map, Value, json};
use std::sync::Arc;

const MAX_TITLE: usize = 160;
const MAX_TEXT: usize = 300;

/// The board over one MCP core: the core that knows the live sessions.
pub struct StoreNow<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    core: Arc<Core<S>>,
}

impl<S: disc::Store> StoreNow<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(core: Arc<Core<S>>) -> Self {
        StoreNow { core }
    }
}

/// A core that reads what the MCP doors read: the same session store, brief
/// settings (the GitHub watcher's state) and device reach. Without them the
/// board would have no sessions and no wait could be judged.
pub(crate) fn core_for(rt: &Runtime) -> Arc<Core<disc_store_file::FileStore>> {
    let core = Core::new(
        Arc::clone(&rt.tron),
        flynnos_mcp::Config {
            read_only: true,
            human: false,
            default_actor: None,
            time_zone: rt.config.time_zone.clone(),
        },
    );
    let core = match &rt.sextant {
        Some(x) => core
            .with_sextant(Arc::clone(&x.sextant))
            .with_brief_cfg(crate::kora_svc::brief_cfg(x.brief_cfg(), rt.kora.as_ref())),
        None => core,
    };
    Arc::new(core.with_reach(rt.reach.clone()))
}

/// The item a text such as `FT-12` names, if it is written like an id.
fn item_id(s: &str) -> Option<u64> {
    let (prefix, n) = s.split_once('-')?;
    make_id(prefix, n.parse().ok()?)
}

/// The title of an item that may be shown, or `None` when the item may not be
/// (gone, voided, a hidden or unknown kind, or no title that is not
/// sensitive).
fn title_of(v: &View, schema: &dyn Schema, id: u64) -> Option<String> {
    let it = v.items.get(&id)?;
    if it.voided || HIDDEN_KINDS.contains(&it.kind.as_str()) || schema.hidden_unless(it).is_some() {
        return None;
    }
    let spec = schema.kind(&it.kind)?;
    let title = TITLE_FIELDS.iter().find_map(|f| plain_str(spec, it, f))?;
    Some(clip(title, MAX_TITLE))
}

/// Is `s` the id of an item that is here and may not be shown?
fn is_hidden(v: &View, schema: &dyn Schema, s: &str) -> bool {
    item_id(s).is_some_and(|id| v.items.contains_key(&id) && title_of(v, schema, id).is_none())
}

fn text(s: &str) -> Value {
    json!(clip(&scrub_person_ids(s), MAX_TEXT))
}

/// A text, number, flag or null; anything with a shape of its own is dropped.
fn plain(x: &Value) -> Value {
    match x {
        Value::String(s) => text(s),
        Value::Number(_) | Value::Bool(_) => x.clone(),
        _ => Value::Null,
    }
}

fn wait(v: &View, schema: &dyn Schema, w: &Value) -> Value {
    if !w.is_object() {
        return Value::Null;
    }
    let mut out = Map::new();
    for k in ["on", "ref", "then", "since_ms", "met"] {
        let x = &w[k];
        let hidden = x.as_str().is_some_and(|s| is_hidden(v, schema, s));
        out.insert(k.into(), if hidden { Value::Null } else { plain(x) });
    }
    Value::Object(out)
}

/// One row cut to the allowed fields. `None`: the row names an item that may
/// not be shown, or (`needs_item`) names none.
fn row(v: &View, schema: &dyn Schema, r: &Value, needs_item: bool) -> Option<Value> {
    let mut out = Map::new();
    match r["item"].as_str().or_else(|| r["id"].as_str()) {
        Some(named) => {
            let title = title_of(v, schema, item_id(named)?)?;
            out.insert("item".into(), json!(named));
            out.insert("title".into(), json!(title));
        }
        None if needs_item => return None,
        None => {}
    }
    for k in [
        "session",
        "work",
        "role",
        "model",
        "state",
        "red",
        "last_write_ms",
        "frees",
        "then",
        "since_ms",
    ] {
        if let Some(x) = r.get(k) {
            out.insert(k.into(), plain(x));
        }
    }
    if let Some(w) = r.get("wait") {
        out.insert("wait".into(), wait(v, schema, w));
    }
    if let Some(holds) = r.get("holds").and_then(Value::as_array) {
        let kept: Vec<Value> = holds
            .iter()
            .filter_map(Value::as_str)
            .filter(|h| !is_hidden(v, schema, h))
            .map(text)
            .collect();
        out.insert("holds".into(), json!(kept));
    }
    Some(Value::Object(out))
}

/// The board as a signed-in person may see it.
fn shown(v: &View, schema: &dyn Schema, board: &Value) -> Value {
    let list = |x: &Value| x.as_array().cloned().unwrap_or_default();
    let rows: Vec<Value> = list(&board["rows"])
        .iter()
        .filter_map(|r| row(v, schema, r, false))
        .collect();

    let top = &board["waiting_on_you"];
    let mut count = top["count"].as_u64().unwrap_or(0);
    let mut frees = top["frees"].as_u64().unwrap_or(0);
    let mut waiting = Vec::new();
    for r in list(&top["rows"]) {
        match row(v, schema, &r, true) {
            Some(r) => waiting.push(r),
            None => {
                count = count.saturating_sub(1);
                frees = frees.saturating_sub(r["frees"].as_u64().unwrap_or(0));
            }
        }
    }

    json!({
        "waiting_on_you": {"count": count, "frees": frees, "rows": waiting},
        "rows": rows,
        "at_ms": board["at_ms"].as_i64(),
    })
}

impl<S: disc::Store + Send + Sync + 'static> NowSource for StoreNow<S>
where
    S::Error: std::fmt::Debug,
{
    fn board(&self) -> Value {
        // the board reads the store itself, so it is built before this read
        let board = flynnos_mcp::now::board(&self.core);
        let schema = self.core.tron.reader().schema().clone();
        self.core.store.read(|v, _| shown(v, &*schema, &board))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use disc_store_file::MemStore;
    use flynnos_items::TestSchema;
    use flynnos_items::ids::display;
    use flynnos_items::model::ItemState;
    use flynnos_items::schema::{FieldSpec, FieldType, KindSpec};
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_tron::{Done, Plugins, Principal, Tron, TronConfig};

    /// 2026-12-06T12:00Z.
    const NOON: i64 = 1_796_558_400_000;

    /// TestSchema plus a `person` kind and a `memo` kind whose title is
    /// sensitive.
    struct Hidden {
        inner: TestSchema,
        kinds: Vec<KindSpec>,
    }

    impl Hidden {
        fn new() -> Self {
            let inner = TestSchema::default();
            let mut kinds = inner.kinds().to_vec();
            let title = |ty| FieldSpec::new("title", ty, true, "title");
            kinds.push(KindSpec {
                name: "person".into(),
                prefix: "PE".into(),
                parent_kinds: vec![],
                fields: vec![title(FieldType::Text { max: 200 })],
            });
            kinds.push(KindSpec {
                name: "memo".into(),
                prefix: "FT".into(),
                parent_kinds: vec![],
                fields: vec![title(FieldType::Sensitive(Box::new(FieldType::Text {
                    max: 200,
                })))],
            });
            Hidden { inner, kinds }
        }
    }

    impl Schema for Hidden {
        fn name(&self) -> &str {
            self.inner.name()
        }
        fn kinds(&self) -> &[KindSpec] {
            &self.kinds
        }
        fn link_types(&self) -> &[flynnos_items::schema::LinkType] {
            self.inner.link_types()
        }
        fn summary_fields(&self) -> &[&str] {
            self.inner.summary_fields()
        }
        fn hidden_unless(&self, _it: &ItemState) -> Option<String> {
            None
        }
    }

    /// A store with a task, a person and a memo, and their ids.
    fn store() -> (Arc<Tron<MemStore>>, [String; 3]) {
        let tron = Arc::new(
            Tron::boot(
                MemStore::new(),
                Plugins::schema_only(Arc::new(Hidden::new())),
                TronConfig::default(),
                Arc::new(ManualClock::new(NOON)),
                Arc::new(CounterRng::default()),
            )
            .unwrap(),
        );
        let me = Principal::human("flynn", "portal:test");
        let ops = json!([
            {"op":"create","kind":"task","as":"$a","fields":{"title":"synthetic alpha"}},
            {"op":"create","kind":"person","as":"$p","fields":{"title":"synthetic person"}},
            {"op":"create","kind":"memo","as":"$s","fields":{"title":"secret-title-synthetic"}}
        ]);
        let p = tron
            .plan(&me, &ops, None)
            .unwrap_or_else(|r| panic!("{:?}", r.problems));
        let c = match tron.apply(&me, p.n, "key-now-0001") {
            Ok(Done::Applied(a)) => a.committed,
            other => panic!("{other:?}"),
        };
        let ids = [0, 1, 2].map(|i| display(c.created[i].0));
        (tron, ids)
    }

    #[test]
    fn people_and_sensitive_titles_never_appear_on_the_board() {
        let (tron, [task, person, memo]) = store();
        let session = |item: &str, wait_ref: &str| {
            json!({"session": "s-1", "item": item, "title": "title from the board",
                "role": "builder", "state": "idle", "red": true,
                "wait": {"on": "item", "ref": wait_ref, "then": format!("ask {person}"),
                    "since_ms": NOON, "met": false},
                "holds": [item, wait_ref, "src/**"], "secret": "extra-synthetic"})
        };
        let board = json!({
            "waiting_on_you": {"count": 3, "frees": 7, "rows": [
                {"item": task, "frees": 2},
                {"item": person, "frees": 4},
                {"item": memo, "frees": 1}
            ]},
            "rows": [session(&task, &memo), session(&person, &task), session(&memo, &task)],
            "at_ms": NOON
        });
        let schema = tron.reader().schema().clone();
        let out = tron.reader().read(|v, _| shown(v, &*schema, &board));
        let all = out.to_string();
        for secret in [
            "synthetic person",
            "secret-title-synthetic",
            "title from the board",
            "extra-synthetic",
            "PE-",
        ] {
            assert!(!all.contains(secret), "{secret} leaked: {all}");
        }
        assert_eq!(out["rows"].as_array().unwrap().len(), 1, "{all}");
        let r = &out["rows"][0];
        assert_eq!(r["title"], "synthetic alpha");
        assert_eq!(r["red"], true);
        assert_eq!(r["wait"]["on"], "item");
        assert_eq!(r["wait"]["ref"], Value::Null);
        assert_eq!(r["holds"], json!([task, "src/**"]));
        assert_eq!(out["waiting_on_you"]["count"], 1);
        assert_eq!(out["waiting_on_you"]["frees"], 2);
        assert_eq!(out["waiting_on_you"]["rows"][0]["item"], task);
        assert_eq!(out["at_ms"], NOON);
    }

    #[test]
    fn an_empty_store_is_an_empty_board_in_the_frozen_shape() {
        let (tron, _) = store();
        let core = Core::new(
            tron,
            flynnos_mcp::Config {
                read_only: true,
                human: false,
                default_actor: None,
                time_zone: flynnos_platform::HomeZone::default(),
            },
        );
        let out = StoreNow::new(Arc::new(core)).board();
        assert_eq!(
            out,
            json!({"waiting_on_you": {"count": 0, "frees": 0, "rows": []}, "rows": [], "at_ms": NOON})
        );
    }
}
