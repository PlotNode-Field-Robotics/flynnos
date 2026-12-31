//! `GET /api/v1/search` over the store (FT-2011): the MCP core's index, the
//! same one `recall` uses, so the service holds it once.

use flynnos_mcp::Core;
use flynnos_portal_api::SearchSource;
use serde_json::Value;
use std::sync::Arc;

pub struct PortalSearch<S: disc::Store>(pub Arc<Core<S>>);

impl<S: disc::Store + Send + Sync + 'static> SearchSource for PortalSearch<S>
where
    S::Error: std::fmt::Debug,
{
    fn search(&self, q: &str, types: &[String], open: Option<bool>) -> Value {
        self.0.portal_search(q, types, open)
    }
}

#[cfg(test)]
mod tests {
    //! What the endpoint and the browser's copy hand a person (RL-53).

    use super::*;
    use crate::portal_find::StoreIndex;
    use disc_store_file::MemStore;
    use flynnos_items::model::Actor;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_mcp::{Config, Ident};
    use flynnos_platform::HomeZone;
    use flynnos_portal_api::{IndexQuery, ItemIndex};
    use flynnos_sextant::Door;
    use flynnos_tron::{Tron, TronConfig};
    use serde_json::json;

    type Ledger = Arc<Tron<MemStore>>;

    /// A ledger, its core and a way to write one op to it.
    fn ledger() -> (Ledger, Arc<Core<MemStore>>, impl Fn(Value)) {
        let zone = HomeZone::default();
        let tron = Arc::new(
            Tron::boot(
                MemStore::new(),
                flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
                TronConfig::default(),
                Arc::new(ManualClock::new(1_796_472_000_000)),
                Arc::new(CounterRng::default()),
            )
            .unwrap(),
        );
        let core = Arc::new(Core::new(
            Arc::clone(&tron),
            Config {
                read_only: false,
                human: true,
                default_actor: None,
                time_zone: zone,
            },
        ));
        let who = Ident {
            actor: Some(Actor {
                agent: "desk".into(),
                session: "desk-conn".into(),
            }),
            door: Door::Local,
            scopes: None,
        };
        let (by, n) = (Arc::clone(&core), std::cell::Cell::new(0));
        let write = move |op: Value| {
            n.set(n.get() + 1);
            let call = |name: &str, args: Value| {
                let r = by.call(name, args.as_object().cloned(), &who);
                let v = r.structured_content.unwrap_or_default();
                assert!(!r.is_error.unwrap_or(false), "{name}: {v}");
                v
            };
            let p = call("plan", json!({"ops": [op]}));
            call(
                "apply",
                json!({"plan_id": p["plan_id"], "idempotency_key": format!("k-door-{:05}", n.get())}),
            );
        };
        (tron, core, write)
    }

    fn copy(tron: &Ledger, since: Option<u64>) -> flynnos_portal_api::IndexPage {
        StoreIndex::with_boot(tron.reader(), [1, 2, 3, 4]).page(&IndexQuery {
            since,
            after: None,
            limit: 100,
        })
    }

    #[test]
    fn neither_the_search_nor_the_copy_names_a_hidden_record() {
        let (tron, core, write) = ledger();
        write(
            json!({"op": "create", "kind": "person", "reason": "synthetic tag",
                "fields": {"full_name": "Ottoline Synthetic"}}),
        );
        // the first person record of an empty ledger
        write(
            json!({"op": "create", "kind": "task", "reason": "synthetic tag",
                "fields": {"subject": "call PE-1 about the gasket", "category": "unsorted",
                    "tags": ["pe-1", "test"], "priority": "low"}}),
        );
        let search = PortalSearch(Arc::clone(&core));
        let answer = search.search("gasket", &[], None);
        assert_eq!(answer["groups"][0]["count"], 1, "{answer}");
        assert!(
            !answer.to_string().to_uppercase().contains("PE-1"),
            "{answer}"
        );
        assert_eq!(search.search("PE-1", &[], None)["groups"], json!([]));

        let page = copy(&tron, None);
        let rows = serde_json::to_string(&page.rows).unwrap();
        assert!(rows.contains("call [hidden] about the gasket"), "{rows}");
        assert!(!rows.to_uppercase().contains("PE-1"), "{rows}");
    }
    #[test]
    fn an_ignored_asset_is_not_in_the_browsers_copy() {
        let (tron, _core, write) = ledger();
        write(
            json!({"op": "create", "kind": "asset", "reason": "synthetic tag",
            "fields": {"name": "Marmalade lathe", "type": "tool"}}),
        );
        let first = copy(&tron, None);
        assert_eq!(first.rows.len(), 1);
        let (id, v) = (first.rows[0].id.clone(), first.rows[0].v.clone());
        write(json!({"op": "update", "id": id, "expected_version": v,
            "set": {"confirm": "ignored"}, "reason": "synthetic check"}));
        // a copy that has it is told it is gone, with nothing about it
        let delta = copy(&tron, Some(first.head));
        assert_eq!(delta.rows.len(), 1);
        assert!(delta.rows[0].gone && delta.rows[0].title.is_none());
        // and a new copy never gets it
        assert!(copy(&tron, None).rows.is_empty());
    }
}
