//! The ticket categories for the Portal (FT-685): the daemon's side of
//! `GET /api/v1/categories`.
//!
//! Every category record that is not voided, in code order: its id and
//! version (what a rename pins), code, label, how many open tickets are filed
//! under that code itself, and `hidden`: archived, or under an area that is.
//! A code or a label the category kind marks sensitive leaves the record out,
//! as everywhere else in the Portal ([`Labels`]).

use crate::portal_find::{Labels, plain_str};
use flynnos_items::engine::version_token;
use flynnos_items::ids::display;
use flynnos_items::model::View;
use flynnos_items::schema::Schema;
use flynnos_items::store::ItemReader;
use flynnos_portal_api::CategorySource;
use flynnos_tickets::kinds::{CATEGORY_KIND, UNSORTED, is_ticket};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The categories over the store's read model.
pub struct StoreCategories<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    reader: ItemReader<S>,
}

impl<S: disc::Store> StoreCategories<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(reader: ItemReader<S>) -> Self {
        StoreCategories { reader }
    }
}

impl<S: disc::Store + Send + Sync + 'static> CategorySource for StoreCategories<S>
where
    S::Error: std::fmt::Debug,
{
    fn list(&self) -> Value {
        let schema = self.reader.schema().clone();
        self.reader.read(|v, _| list_of(v, &*schema))
    }
}

fn list_of(v: &View, schema: &dyn Schema) -> Value {
    let labels = Labels::of(v, schema);
    let mut open: BTreeMap<&str, usize> = BTreeMap::new();
    for it in v
        .items
        .values()
        .filter(|i| !i.voided && i.closed.is_none() && is_ticket(&i.kind))
    {
        let Some(spec) = schema.kind(&it.kind) else {
            continue;
        };
        let code = plain_str(spec, it, "category").unwrap_or(UNSORTED);
        *open.entry(code).or_default() += 1;
    }
    let count = |code: &str| open.get(code).copied().unwrap_or(0);
    let mut rows: Vec<(&str, Value)> = Vec::new();
    if let Some(spec) = schema.kind(CATEGORY_KIND) {
        for it in v
            .items
            .values()
            .filter(|i| i.kind == CATEGORY_KIND && !i.voided)
        {
            let Some(code) = plain_str(spec, it, "code") else {
                continue;
            };
            // the label as the rest of the Portal shows it
            let Some(label) = labels.get(code) else {
                continue;
            };
            rows.push((
                code,
                json!({
                    "id": display(it.id),
                    "v": version_token(it.version),
                    "code": code,
                    "label": label,
                    "hidden": !labels.is_live(code),
                    "open": count(code),
                }),
            ));
        }
    }
    rows.sort_by(|a, b| a.0.cmp(b.0));
    json!({
        "unsorted_open": count(UNSORTED),
        "categories": rows.into_iter().map(|(_, r)| r).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use disc_store_file::MemStore;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_platform::HomeZone;
    use flynnos_tron::{Done, Principal, Tron, TronConfig};
    use std::sync::Arc;

    fn boot() -> Tron<MemStore> {
        Tron::boot(
            MemStore::new(),
            flynnos_mcp::default_plugins(&HomeZone::default()).unwrap(),
            TronConfig::default(),
            Arc::new(ManualClock::new(1_800_000_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap()
    }

    fn run(t: &Tron<MemStore>, who: &Principal, ops: Value) {
        let p = t
            .plan(who, &ops, None)
            .unwrap_or_else(|r| panic!("{:?}", r.problems));
        let key = format!("key-cat-{:04}", p.n);
        assert!(matches!(t.apply(who, p.n, &key), Ok(Done::Applied(_))));
    }

    fn area(t: &Tron<MemStore>, op: Value) {
        run(
            t,
            &Principal::web_owner("flynn", "portal:s-1", "pk-0001"),
            json!([op]),
        );
    }

    #[test]
    fn every_category_is_listed_with_its_own_open_count_and_whether_it_is_hidden() {
        let t = boot();
        let me = Principal::web_human("flynn", "portal:s-1");
        let list = || StoreCategories::new(t.reader()).list();
        assert_eq!(list(), json!({"unsorted_open": 0, "categories": []}));
        area(
            &t,
            json!({"op": "add_category", "code": "shed", "label": "Shed"}),
        );
        area(
            &t,
            json!({"op": "add_category", "code": "home", "label": "Home"}),
        );
        run(
            &t,
            &me,
            json!([{"op": "add_category", "code": "home.solar", "label": "Solar"},
                   {"op": "add_category", "code": "home.roof", "label": "Roof"}]),
        );
        run(
            &t,
            &me,
            json!([
                {"op": "create", "kind": "task", "fields": {"subject": "Synthetic a", "category": "home.solar"}},
                {"op": "create", "kind": "task", "fields": {"subject": "Synthetic b", "category": "home.solar"}},
                {"op": "create", "kind": "task", "fields": {"subject": "Synthetic c"}},
            ]),
        );
        run(
            &t,
            &me,
            json!([{"op": "close", "id": "FT-2", "expected_version": "v:1"}]),
        );
        run(
            &t,
            &me,
            json!([{"op": "archive_category", "code": "home.roof"}]),
        );
        let l = list();
        assert_eq!(l["unsorted_open"], 1);
        let rows: Vec<(&str, bool, u64)> = l["categories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["code"].as_str().unwrap(),
                    c["hidden"].as_bool().unwrap(),
                    c["open"].as_u64().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("home", false, 0),
                ("home.roof", true, 0),
                ("home.solar", false, 1),
                ("shed", false, 0)
            ]
        );
        assert_eq!(l["categories"][2]["label"], "Solar");
        assert_eq!(l["categories"][1]["v"], "v:2");
        // a hidden area hides what is under it, and the count stays
        area(&t, json!({"op": "archive_category", "code": "home"}));
        let l = list();
        assert_eq!(l["categories"][2]["hidden"], true);
        assert_eq!(l["categories"][2]["open"], 1);
        assert_eq!(l["categories"][3]["hidden"], false);
    }
}
