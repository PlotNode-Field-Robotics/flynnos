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

    #[test]
    fn neither_the_search_nor_the_copy_names_a_hidden_record() {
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
                human: false,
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
        let write = |n: u32, op: Value| {
            let call = |name: &str, args: Value| {
                let r = core.call(name, args.as_object().cloned(), &who);
                let v = r.structured_content.unwrap_or_default();
                assert!(!r.is_error.unwrap_or(false), "{name}: {v}");
                v
            };
            let p = call("plan", json!({"ops": [op]}));
            call(
                "apply",
                json!({"plan_id": p["plan_id"], "idempotency_key": format!("k-door-{n:05}")}),
            );
        };
        write(
            1,
            json!({"op": "create", "kind": "person", "reason": "synthetic tag",
                "fields": {"full_name": "Ottoline Synthetic"}}),
        );
        // the first person record of an empty ledger
        write(
            2,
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

        let page = StoreIndex::with_boot(tron.reader(), [1, 2, 3, 4]).page(&IndexQuery {
            since: None,
            after: None,
            limit: 100,
        });
        let rows = serde_json::to_string(&page.rows).unwrap();
        assert!(rows.contains("call [hidden] about the gasket"), "{rows}");
        assert!(!rows.to_uppercase().contains("PE-1"), "{rows}");
    }
}
