//! The status updates for the Portal (FT-677): the daemon's side of
//! `GET /api/v1/status-updates`.
//!
//! Read from the item store's read model, newest first, the whole log. A row
//! says when it was written and by whom (the write's own time and writer), its
//! title, body and health, who corrected it last if anyone did, and the
//! records it is about.
//!
//! An update written with no body but a range (`from_m`, `to_m`) also gets
//! `drawn`: the body worked out from the ledger for that range (FT-1913), the
//! same one `get @status/SU-n/body` gives an agent. One with a typed body is
//! sent as it always was.
//!
//! Drawing walks the ledger under the store's lock, so it is kept small: only
//! the newest [`DRAWN_UPDATES`] of a reply are drawn (the rest say
//! `drawn_left_out`), each up to [`DRAWN_BYTES`] (`cut` says rows were left
//! out), one lock for each, and what was drawn is kept until the ledger
//! moves.
//!
//! The same limits as the item page: a field the kind marks sensitive is not
//! sent, every text is scrubbed of person ids, and a record it names is linked
//! only when the Portal may show it (it exists, is not voided and is not a
//! hidden kind).

use crate::portal_find::{HIDDEN_KINDS, TITLE_FIELDS, clip, plain_str};
use crate::portal_item::{hidden_prefixes, scrub};
use flynnos_items::ids::display;
use flynnos_items::model::{ItemState, View};
use flynnos_items::plan::parse_id;
use flynnos_items::schema::{Schema, is_sensitive};
use flynnos_items::store::ItemReader;
use flynnos_mcp::status_draw::{DrawCx, draw, fit};
use flynnos_platform::HomeZone;
use flynnos_portal_api::{StatusQuery, StatusSource};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The most updates of one reply that are drawn.
const DRAWN_UPDATES: usize = 5;
/// The most bytes of one drawn body.
const DRAWN_BYTES: usize = 12 * 1024;
/// The most drawn bodies kept (pages further back draw others).
const KEPT: usize = 2 * DRAWN_UPDATES;

const MAX_TITLE: usize = 200;
const MAX_NAME: usize = 80;

/// The status updates over the store's read model.
pub struct StoreStatus<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    reader: ItemReader<S>,
    /// The home time zone: the drawn bodies say times in it.
    zone: HomeZone,
    kept: Mutex<Kept>,
}

/// Drawn bodies, by update, all as of the ledger position `head`. Only what
/// is sent is held: no records.
#[derive(Default)]
struct Kept {
    head: u64,
    drawn: BTreeMap<u64, Value>,
}

impl<S: disc::Store> StoreStatus<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(reader: ItemReader<S>, zone: HomeZone) -> Self {
        StoreStatus {
            reader,
            zone,
            kept: Mutex::default(),
        }
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The drawn body of update `id`, from what is kept or drawn now under a
    /// lock of its own. `head` is where the ledger stood for this reply.
    fn drawn(
        &self,
        schema: &Arc<dyn Schema>,
        hidden: &[String],
        head: u64,
        id: u64,
    ) -> Option<Value> {
        {
            let mut kept = self.kept();
            if kept.head != head {
                kept.head = head;
                kept.drawn.clear();
            }
            if let Some(d) = kept.drawn.get(&id) {
                return Some(d.clone());
            }
        }
        // the store lock is taken with `kept` free
        let (at, drawn) = self.reader.read(|v, now| {
            let it = v.items.get(&id).filter(|i| !i.voided);
            let d = it.and_then(|it| drawn_of(v, &**schema, it, hidden, &self.zone, now));
            (v.last_seq, d)
        });
        let drawn = drawn?;
        let mut kept = self.kept();
        if kept.head == at {
            if kept.drawn.len() >= KEPT {
                kept.drawn.clear();
            }
            kept.drawn.insert(id, drawn.clone());
        }
        Some(drawn)
    }
}

impl<S: disc::Store + Send + Sync + 'static> StatusSource for StoreStatus<S>
where
    S::Error: std::fmt::Debug,
{
    fn list(&self, q: &StatusQuery) -> Value {
        let schema = self.reader.schema().clone();
        let hidden = hidden_prefixes(&*schema);
        let (mut page, ranged, head) = self
            .reader
            .read(|v, now| (page_from(v, &*schema, now, q), to_draw(v, q), v.last_seq));
        for (n, (row, id)) in ranged.into_iter().enumerate() {
            if n >= DRAWN_UPDATES {
                page["updates"][row]["drawn_left_out"] = json!(true);
            } else if let Some(d) = self.drawn(&schema, &hidden, head, id) {
                page["updates"][row]["drawn"] = d;
            }
        }
        page
    }
}

/// The records an update names that the Portal may show, with their titles.
fn items_of(v: &View, schema: &dyn Schema, it: &ItemState, hidden: &[String]) -> Vec<Value> {
    let plain = schema
        .kind(&it.kind)
        .and_then(|s| s.field("items"))
        .is_some_and(|f| !is_sensitive(&f.ty));
    let Some(ids) = it
        .fields
        .get("items")
        .filter(|_| plain)
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    ids.iter()
        .filter_map(Value::as_str)
        .filter_map(|s| parse_id(schema, s).ok())
        .filter_map(|n| v.items.get(&n))
        .filter(|x| !x.voided && !HIDDEN_KINDS.contains(&x.kind.as_str()))
        .map(|x| {
            let title = schema
                .kind(&x.kind)
                .and_then(|s| TITLE_FIELDS.iter().find_map(|f| plain_str(s, x, f)))
                .map(|t| scrub(&clip(t, MAX_TITLE), hidden));
            json!({"id": display(x.id), "kind": x.kind, "title": title})
        })
        .collect()
}

/// Every text of `v`, with person ids hidden.
fn scrub_all(v: &mut Value, hidden: &[String]) {
    match v {
        Value::String(s) => *s = scrub(s, hidden),
        Value::Array(a) => a.iter_mut().for_each(|x| scrub_all(x, hidden)),
        Value::Object(o) => o.values_mut().for_each(|x| scrub_all(x, hidden)),
        _ => {}
    }
}

/// Whether an update was written with a range and no body, so it is drawn.
fn is_ranged(it: &ItemState) -> bool {
    !it.fields.contains_key("body")
        && ["from_m", "to_m"]
            .iter()
            .all(|f| it.fields.get(*f).is_some_and(Value::is_u64))
}

/// The rows of the page `q` asks for that are to be drawn, newest first: the
/// place in the page and the update.
fn to_draw(v: &View, q: &StatusQuery) -> Vec<(usize, u64)> {
    flynnos_records::status_updates(v, q.before)
        .take(q.limit)
        .enumerate()
        .filter(|(_, it)| is_ranged(it))
        .map(|(row, it)| (row, it.id))
        .collect()
}

/// The body drawn for an update that was written with a range and no body.
fn drawn_of(
    v: &View,
    schema: &dyn Schema,
    it: &ItemState,
    hidden: &[String],
    zone: &HomeZone,
    now: i64,
) -> Option<Value> {
    if !is_ranged(it) {
        return None;
    }
    let marker = |f: &str| it.fields.get(f).and_then(Value::as_u64);
    let (from, to) = (marker("from_m")?, marker("to_m")?);
    let local = |t: i64| zone.format(t);
    // a written update's range is in the past: nothing waits "now"
    let wait = |_: u64| None;
    let cx = DrawCx {
        now,
        local: &local,
        wait: &wait,
    };
    let mut out = draw(v, schema, from, to.min(v.last_seq), &cx);
    scrub_all(&mut out, hidden);
    fit(&mut out, DRAWN_BYTES);
    Some(out)
}

fn row_of(v: &View, schema: &dyn Schema, it: &ItemState, hidden: &[String]) -> Value {
    let spec = schema.kind(&it.kind);
    let text = |f: &str| {
        spec.and_then(|s| plain_str(s, it, f))
            .map(|t| scrub(t, hidden))
    };
    let name = |n: &str| scrub(&clip(n, MAX_NAME), hidden);
    let role = v
        .journal
        .get(&it.created.rc)
        .and_then(|j| j.blob.get("role"))
        .and_then(Value::as_str);
    let mut row = json!({
        "id": display(it.id),
        "at_ms": it.created.t,
        "who": {"name": name(&it.created.agent), "role": role},
        "title": text("title"),
        "health": text("health"),
        "body": text("body"),
        "edited": flynnos_records::corrected(it).map(|m| json!({
            "at_ms": m.t,
            "by": name(&m.agent),
        })),
        "items": items_of(v, schema, it, hidden),
    });
    if let Some(j) = text("judgement") {
        row["judgement"] = json!(j);
    }
    row
}

/// One page, newest first, nothing drawn yet. `next` is the `before` of the
/// next page, or null.
pub fn page_from(v: &View, schema: &dyn Schema, now: i64, q: &StatusQuery) -> Value {
    let hidden = hidden_prefixes(schema);
    let mut live = flynnos_records::status_updates(v, q.before);
    let page: Vec<&ItemState> = live.by_ref().take(q.limit).collect();
    let next = live.next().and_then(|_| page.last()).map(|i| display(i.id));
    json!({
        "now_ms": now,
        "total": flynnos_records::status_updates(v, None).count(),
        "updates": page.iter().map(|i| row_of(v, schema, i, &hidden)).collect::<Vec<_>>(),
        "next": next,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use disc_store_file::MemStore;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_platform::HomeZone;
    use flynnos_portal_api::{IndexQuery, ItemIndex};
    use flynnos_tron::{Done, Principal, Tron, TronConfig};
    use std::sync::Arc;

    const T: i64 = 1_800_000_000_000;
    const DAY: i64 = 86_400_000;

    struct Rig {
        tron: Tron<MemStore>,
        clock: Arc<ManualClock>,
        keys: u32,
    }

    fn rig() -> Rig {
        let clock = Arc::new(ManualClock::new(T));
        let tron = Tron::boot(
            MemStore::new(),
            flynnos_mcp::default_plugins(&HomeZone::default()).unwrap(),
            TronConfig::default(),
            clock.clone(),
            Arc::new(CounterRng::default()),
        )
        .unwrap();
        Rig {
            tron,
            clock,
            keys: 0,
        }
    }

    impl Rig {
        fn write(&mut self, ops: Value) {
            self.keys += 1;
            let who = Principal::mcp("helper-a", "s-agent-1");
            let p = self
                .tron
                .plan(&who, &ops, None)
                .unwrap_or_else(|r| panic!("{:?}", r.problems));
            let key = format!("key-status-{:04}", self.keys);
            assert!(matches!(
                self.tron.apply(&who, p.n, &key),
                Ok(Done::Applied(_))
            ));
        }

        fn update(&mut self, fields: Value) {
            self.write(json!([{"op": "create", "kind": "status_update", "fields": fields}]));
        }

        fn page(&self, limit: usize, before: Option<u64>) -> Value {
            StoreStatus::new(self.tron.reader(), HomeZone::default())
                .list(&StatusQuery { limit, before })
        }
    }

    fn ids(page: &Value) -> Vec<&str> {
        page["updates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn an_empty_log_is_an_empty_page() {
        let p = rig().page(10, None);
        assert_eq!(p["total"], 0);
        assert_eq!(p["updates"], json!([]));
        assert!(p["next"].is_null());
    }

    #[test]
    fn the_whole_log_pages_newest_first_and_skips_voided_ones() {
        let mut r = rig();
        for i in 1..=5 {
            r.update(json!({"title": format!("Synthetic {i}"), "body": "Done."}));
            // days apart: nothing falls out of this list with age
            r.clock.advance(3 * DAY);
        }
        r.write(
            json!([{"op": "void", "id": "SU-4", "expected_version": "v:1", "reason": "wrong"}]),
        );
        let a = r.page(2, None);
        assert_eq!(ids(&a), ["SU-5", "SU-3"]);
        assert_eq!((&a["total"], &a["next"]), (&json!(4), &json!("SU-3")));
        let b = r.page(2, Some(3));
        assert_eq!(ids(&b), ["SU-2", "SU-1"]);
        assert!(b["next"].is_null());
        assert_eq!(ids(&r.page(2, Some(1))), Vec::<&str>::new());
    }

    #[test]
    fn a_row_says_when_who_what_and_links_only_what_may_be_shown() {
        let mut r = rig();
        r.write(json!([
            {"op": "create", "kind": "task", "fields": {"subject": "Synthetic pump, ask PE-1"}},
            {"op": "create", "kind": "task", "fields": {"subject": "Synthetic voided"}},
            {"op": "create", "kind": "person", "fields": {"full_name": "Synthetic Person"}},
        ]));
        r.write(json!([{"op": "void", "id": "FT-2", "expected_version": "v:1", "reason": "x"}]));
        r.update(
            json!({"title": "Pump fixed with PE-1", "body": "- **Pump** back on, see PE-1",
            "health": "on_track", "items": ["FT-1", "FT-2", "FT-99"]}),
        );
        let p = r.page(10, None);
        let row = &p["updates"][0];
        assert_eq!(row["at_ms"], T);
        assert_eq!(row["who"], json!({"name": "helper-a", "role": "agent"}));
        assert_eq!(row["title"], "Pump fixed with [hidden]");
        assert_eq!(row["body"], "- **Pump** back on, see [hidden]");
        assert_eq!(row["health"], "on_track");
        assert!(row["edited"].is_null());
        assert_eq!(
            row["items"],
            json!([{"id": "FT-1", "kind": "task", "title": "Synthetic pump, ask [hidden]"}])
        );
        // a correction keeps the time and the author, and says who and when
        r.clock.advance(DAY);
        r.write(
            json!([{"op": "update", "id": "SU-1", "expected_version": "v:1",
            "set": {"title": "Pump fixed"}}]),
        );
        let p = r.page(10, None);
        let row = &p["updates"][0];
        assert_eq!(
            (&row["title"], &row["at_ms"]),
            (&json!("Pump fixed"), &json!(T))
        );
        assert_eq!(row["edited"], json!({"at_ms": T + DAY, "by": "helper-a"}));
    }

    #[test]
    fn a_range_with_no_body_is_drawn_and_a_typed_body_is_left_alone() {
        let mut r = rig();
        r.write(json!([
            {"op": "create", "kind": "task", "fields": {"subject": "Synthetic lamp, ask PE-1"}},
            {"op": "create", "kind": "person", "fields": {"full_name": "Synthetic Person"}},
        ]));
        r.write(json!([{"op": "close", "id": "FT-1", "expected_version": "v:1"}]));
        let to = r.tron.reader().read(|v, _| v.last_seq);
        r.update(json!({"title": "Drawn", "from_m": 0, "to_m": to, "judgement": "Fine"}));
        r.update(json!({"title": "Typed", "body": "Done.", "from_m": 0, "to_m": to}));
        let p = r.page(10, None);
        let (typed, drawn) = (&p["updates"][0], &p["updates"][1]);
        assert!(typed.get("drawn").is_none() && typed.get("judgement").is_none());
        assert_eq!(drawn["judgement"], "Fine");
        assert!(drawn["body"].is_null());
        let done = &drawn["drawn"]["sections"][0];
        assert_eq!(done["key"], "done", "{drawn}");
        assert_eq!(done["rows"][0]["id"], "FT-1");
        assert_eq!(done["rows"][0]["title"], "Synthetic lamp, ask [hidden]");
    }

    #[test]
    fn regression_review_only_the_newest_are_drawn_and_kept_until_the_ledger_moves() {
        let mut r = rig();
        r.write(json!([{"op": "create", "kind": "task", "fields": {"subject": "Synthetic lamp"}}]));
        r.write(json!([{"op": "close", "id": "FT-1", "expected_version": "v:1"}]));
        let to = r.tron.reader().read(|v, _| v.last_seq);
        for i in 1..=7 {
            r.update(json!({"title": format!("Synthetic {i}"), "from_m": 0, "to_m": to}));
        }
        let source = StoreStatus::new(r.tron.reader(), HomeZone::default());
        let q = StatusQuery {
            limit: 10,
            before: None,
        };
        let p = source.list(&q);
        for (n, row) in p["updates"].as_array().unwrap().iter().enumerate() {
            assert_eq!(row.get("drawn").is_some(), n < DRAWN_UPDATES, "{row}");
            assert_eq!(
                row.get("drawn_left_out").is_some(),
                n >= DRAWN_UPDATES,
                "{row}"
            );
        }
        assert_eq!(source.kept().drawn.len(), DRAWN_UPDATES);
        let head = source.kept().head;
        assert_eq!(source.list(&q)["updates"], p["updates"]);
        assert_eq!(source.kept().head, head);
        // a write moves the ledger: what was kept is drawn again
        r.write(json!([{"op": "create", "kind": "task", "fields": {"subject": "Synthetic more"}}]));
        source.list(&q);
        assert!(source.kept().head > head);
        assert_eq!(source.kept().drawn.len(), DRAWN_UPDATES);
    }

    #[test]
    fn regression_review_drawn_times_are_in_the_home_zone() {
        let mut r = rig();
        r.write(json!([{"op": "create", "kind": "task",
            "fields": {"subject": "Synthetic ask", "status": "waiting", "waiting_on": "owner: a colour"}}]));
        let to = r.tron.reader().read(|v, _| v.last_seq);
        r.update(json!({"title": "Waiting", "from_m": 0, "to_m": to}));
        let zone = HomeZone::parse("Asia/Tokyo").expect("a zone");
        let want = zone.format(T);
        let p = StoreStatus::new(r.tron.reader(), zone).list(&StatusQuery {
            limit: 10,
            before: None,
        });
        assert!(p["updates"][0]["drawn"].to_string().contains(&want), "{p}");
    }

    #[test]
    fn regression_review_a_drawn_body_is_capped_and_says_so() {
        let mut r = rig();
        let line = "synthetic checklist line ".repeat(6);
        let lines: Vec<Value> = (0..6)
            .map(|_| json!({"text": line, "done": false}))
            .collect();
        let creates: Vec<Value> = (1..=25)
            .map(|i| {
                json!({"op": "create", "kind": "build",
                    "fields": {"subject": format!("Synthetic build {i}"), "acceptance": lines}})
            })
            .collect();
        r.write(Value::Array(creates));
        let closes: Vec<Value> = (1..=25)
            .map(|i| json!({"op": "close", "id": format!("FT-{i}"), "expected_version": "v:1"}))
            .collect();
        r.write(Value::Array(closes));
        let to = r.tron.reader().read(|v, _| v.last_seq);
        r.update(json!({"title": "Big", "from_m": 0, "to_m": to}));
        let drawn = r.page(10, None)["updates"][0]["drawn"].clone();
        assert!(drawn.to_string().len() <= DRAWN_BYTES, "{drawn}");
        assert!(drawn["cut"].is_string(), "{drawn}");
        assert_eq!(drawn["counts"]["scope_cuts"], 25, "{drawn}");
    }

    /// The index the browser keeps holds every record; the Tickets list shows
    /// `FT-n` rows only, so an update is never one of them.
    #[test]
    fn its_index_row_is_not_a_tickets() {
        let mut r = rig();
        r.update(json!({"title": "Synthetic", "body": "Secret-free body"}));
        let page = crate::portal_find::StoreIndex::new(r.tron.reader()).page(&IndexQuery {
            since: None,
            after: None,
            limit: 10,
        });
        assert_eq!(page.rows.len(), 1);
        let row = &page.rows[0];
        assert_eq!(
            (row.id.as_str(), row.kind.as_deref()),
            ("SU-1", Some("status_update"))
        );
        assert!(row.lane.is_none() && row.status.is_none() && !row.needs_you);
    }
}
