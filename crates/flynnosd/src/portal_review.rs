//! What the Portal's Review stack needs from the store (stage 5).
//!
//! The stack is one list of things waiting for a yes or a no (F-065.2):
//! unverified facts and proposals, never routine agent writes (F-057.1). It is
//! built from a list of [`Provider`]s, each a plain function over the item
//! store's read model that returns cards. Today there is one provider, the
//! unconfirmed assets ([`unconfirmed_assets`]). The two the design adds later
//! are more entries in [`PROVIDERS`] and need no change to the route or the
//! page:
//!
//! * HA link suggestions (stage 10): a card that proposes linking an asset to
//!   a Home Assistant device. Confirm would write the link.
//! * Adopt-a-sticker proposals (stage 12): a card that proposes a schedule
//!   for a stickered asset. Confirm would accept it.
//!
//! A card is `{"id", "kind", "title", "facts": [{"label","value"}], "note",
//! "confidence", "why", "proposed_by", "v", "asked"}`. Only fields a kind does
//! not mark sensitive are ever read (a serial number, a plate and the ids in
//! other systems never leave the store), and people records are never listed
//! (RL-53). The decisions are not here: the route runs them through the
//! command runner as the signed-in person, so TRON's rules (an agent-grade
//! writer confirms only an asset assessed at 0.9 or more, AS-002) apply as
//! they do everywhere.

use crate::portal_find::{HIDDEN_KINDS, clip, plain_str};
use flynnos_items::ids::display;
use flynnos_items::model::View;
use flynnos_items::schema::Schema;
use flynnos_items::store::ItemReader;
use flynnos_portal_api::{ASK_PREFIX, ReviewSource};
use serde_json::{Value, json};
use std::cmp::Ordering;

/// The most cards in one answer; `total` still counts them all.
pub const MAX_CARDS: usize = 100;
const MAX_TEXT: usize = 200;
const MAX_NOTE: usize = 400;

/// One source of cards. Cards come back with a sort key: higher is first.
type Provider = fn(&View, &dyn Schema, i64) -> Vec<Card>;

/// The providers, in no particular order (the stack is sorted as a whole).
/// A new kind of proposal is a new function here.
const PROVIDERS: &[Provider] = &[unconfirmed_assets];

struct Card {
    json: Value,
    /// Asked cards go last; then the more sure first; then by id.
    asked: bool,
    confidence: f64,
    n: u64,
}

fn order(a: &Card, b: &Card) -> Ordering {
    a.asked
        .cmp(&b.asked)
        .then(b.confidence.total_cmp(&a.confidence))
        .then(a.n.cmp(&b.n))
}

/// The review stack over the item store.
pub struct StoreReview<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    reader: ItemReader<S>,
}

impl<S: disc::Store> StoreReview<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(reader: ItemReader<S>) -> Self {
        StoreReview { reader }
    }
}

/// The unconfirmed assets (`confirm` unconfirmed or never set), as cards.
/// An asset the owner ignored or confirmed is not here; a voided one is not.
fn unconfirmed_assets(v: &View, schema: &dyn Schema, _now: i64) -> Vec<Card> {
    let Some(spec) = schema.kind("asset") else {
        return Vec::new();
    };
    v.items
        .iter()
        .filter(|(_, it)| it.kind == "asset" && !it.voided)
        .filter(|(_, it)| {
            it.fields
                .get("confirm")
                .and_then(Value::as_str)
                .is_none_or(|c| c == "unconfirmed")
        })
        .map(|(n, it)| {
            let text = |f: &str| plain_str(spec, it, f).map(|t| clip(t, MAX_TEXT));
            let mut facts = Vec::new();
            for (label, f) in [
                ("Type", "type"),
                ("Make", "make"),
                ("Model", "model"),
                ("Lifecycle", "lifecycle"),
            ] {
                if let Some(t) = text(f) {
                    facts.push(json!({"label": label, "value": t}));
                }
            }
            let review = it.fields.get("review");
            let confidence = review
                .and_then(|r| r.get("confidence"))
                .and_then(Value::as_f64);
            let why = review
                .and_then(|r| r.get("reason"))
                .and_then(Value::as_str)
                .map(|t| clip(t, MAX_TEXT));
            let by = review
                .and_then(|r| r.get("by"))
                .and_then(Value::as_str)
                .map(|t| clip(t, 80));
            // asked, and nothing has changed since: waiting on an agent
            let asked = v.comments.get(n).is_some_and(|cs| {
                cs.iter().any(|c| {
                    // only Flynn's own ask counts: the Portal writer on a
                    // portal session, never another comment with the prefix
                    c.body.starts_with(ASK_PREFIX)
                        && c.meta.agent == "flynn"
                        && c.meta.session.starts_with("portal:")
                        && c.meta.t >= it.updated.t
                })
            });
            Card {
                json: json!({
                    "id": display(*n),
                    "kind": "asset",
                    "title": text("name").unwrap_or_else(|| display(*n)),
                    "facts": facts,
                    "note": plain_str(spec, it, "notes").map(|t| clip(t, MAX_NOTE)),
                    "confidence": confidence,
                    "why": why,
                    "assessed_by": by,
                    "proposed_by": clip(&it.created.agent, 80),
                    "v": flynnos_items::engine::version_token(it.version),
                    "asked": asked,
                }),
                asked,
                confidence: confidence.unwrap_or(-1.0),
                n: *n,
            }
        })
        .collect()
}

impl<S: disc::Store + Send + Sync + 'static> ReviewSource for StoreReview<S>
where
    S::Error: std::fmt::Debug,
{
    fn stack(&self) -> Value {
        let schema = self.reader.schema().clone();
        self.reader.read(|v, now| {
            let head = if v.any_entry { v.last_seq + 1 } else { 0 };
            let mut cards: Vec<Card> = PROVIDERS.iter().flat_map(|p| p(v, &*schema, now)).collect();
            // a person's record is never a card, whatever a provider returned
            cards.retain(|c| {
                c.json["kind"]
                    .as_str()
                    .is_none_or(|k| !HIDDEN_KINDS.contains(&k))
            });
            cards.sort_by(order);
            let total = cards.len();
            let asked = cards.iter().filter(|c| c.asked).count();
            let items: Vec<Value> = cards.into_iter().take(MAX_CARDS).map(|c| c.json).collect();
            json!({"head": head, "total": total, "asked": asked, "items": items})
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use disc_store_file::MemStore;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_platform::HomeZone;
    use flynnos_tron::{ApplyErr, Done, Principal, Tron, TronConfig};
    use std::sync::Arc;

    fn tron() -> (Arc<Tron<MemStore>>, Arc<ManualClock>) {
        let clock = Arc::new(ManualClock::new(1_800_000_000_000));
        let t = Tron::boot(
            MemStore::new(),
            flynnos_mcp::default_plugins(&HomeZone::default()).unwrap(),
            TronConfig::default(),
            clock.clone(),
            Arc::new(CounterRng::default()),
        )
        .unwrap();
        (Arc::new(t), clock)
    }

    fn agent() -> Principal {
        Principal::mcp("desk-a", "desk-a-s1")
    }

    /// Plan then apply, as the Portal route does; the item ids created.
    fn run(t: &Tron<MemStore>, who: &Principal, ops: Value, key: &str) -> Vec<String> {
        let out = t.plan(who, &ops, None).unwrap_or_else(|r| panic!("{r:?}"));
        match t.apply(who, out.n, key) {
            Ok(Done::Applied(a)) => a
                .committed
                .created
                .iter()
                .map(|(id, _)| display(*id))
                .collect(),
            Ok(_) => panic!("not applied"),
            Err(ApplyErr::Failed { failure, .. }) => panic!("{failure:?}"),
            Err(_) => panic!("apply refused"),
        }
    }

    /// A connector's import, so an agent may assess it (AS-011).
    fn import(t: &Tron<MemStore>, ext: &str, name: &str, key: &str) -> String {
        run(
            t,
            &Principal::connector("ha-import", "c1"),
            json!([{"op": "import_asset", "source": "ha", "external_id": ext,
                    "fields": {"name": name, "type": "appliance", "make": "Synthco",
                               "model": "Model 9", "serial": "SYNTH-SERIAL-0001"}}]),
            key,
        )
        .remove(0)
    }

    fn stack(t: &Arc<Tron<MemStore>>) -> Value {
        StoreReview::new(t.reader()).stack()
    }

    fn ids(s: &Value) -> Vec<String> {
        s["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn an_empty_ledger_has_an_empty_stack() {
        let s = stack(&tron().0);
        assert_eq!(s["total"], 0);
        assert_eq!(s["items"], json!([]));
    }

    #[test]
    fn unconfirmed_assets_are_cards_and_a_serial_never_is() {
        let (t, _clock) = tron();
        let a = import(&t, "dev-1", "Synthetic freezer", "key-rv-0001");
        let s = stack(&t);
        assert_eq!(s["total"], 1);
        let c = &s["items"][0];
        assert_eq!(c["id"], json!(a));
        assert_eq!(c["kind"], "asset");
        assert_eq!(c["title"], "Synthetic freezer");
        assert_eq!(c["proposed_by"], "ha-import");
        assert_eq!(c["confidence"], Value::Null);
        assert_eq!(c["asked"], false);
        assert!(c["v"].as_str().unwrap().starts_with("v:"));
        let facts = c["facts"].to_string();
        assert!(
            facts.contains("Synthco") && facts.contains("Model 9"),
            "{facts}"
        );
        // the sensitive field is nowhere in the answer
        assert!(!s.to_string().contains("SYNTH-SERIAL"), "{s}");
    }

    #[test]
    fn a_confirmed_or_ignored_asset_leaves_the_stack_and_routine_writes_never_enter() {
        let (t, _clock) = tron();
        let a = import(&t, "dev-1", "Synthetic freezer", "key-rv-0010");
        let b = import(&t, "dev-2", "Synthetic guest phone", "key-rv-0011");
        let c = import(&t, "dev-3", "Synthetic pump", "key-rv-0012");
        // routine agent writes: a captured idea and a ticket are not cards
        t.apply_inline(
            &agent(),
            &json!([{"op": "capture", "subject": "routine note"}]),
            "key-rv-0013",
        )
        .unwrap();
        assert_eq!(stack(&t)["total"], 3);
        // the owner path: a human on the web ignores one with a reason
        let me = Principal::web_human("flynn", "portal:s-1");
        run(
            &t,
            &me,
            json!([{"op": "ignore", "id": b, "reason": "a guest's phone"}]),
            "key-rv-0014",
        );
        // an agent assesses one high enough to confirm
        run(
            &t,
            &agent(),
            json!([{"op": "assess", "id": c, "confidence": 0.95, "reason": "serial on the receipt"},
                   {"op": "confirm", "id": c}]),
            "key-rv-0015",
        );
        let s = stack(&t);
        assert_eq!(ids(&s), vec![a]);
        assert_eq!(s["total"], 1);
    }

    #[test]
    fn the_stack_is_most_sure_first_and_asked_cards_go_last() {
        let (t, clock) = tron();
        let a = import(&t, "dev-1", "Synthetic one", "key-rv-0020");
        let b = import(&t, "dev-2", "Synthetic two", "key-rv-0021");
        let c = import(&t, "dev-3", "Synthetic three", "key-rv-0022");
        run(
            &t,
            &agent(),
            json!([{"op": "assess", "id": b, "confidence": 0.7, "reason": "name only"}]),
            "key-rv-0023",
        );
        run(
            &t,
            &agent(),
            json!([{"op": "assess", "id": c, "confidence": 0.8, "reason": "model matches"}]),
            "key-rv-0024",
        );
        // no assessment (a): last of the three; 0.8 (c) then 0.7 (b)
        assert_eq!(ids(&stack(&t)), vec![c.clone(), b.clone(), a.clone()]);
        let c0 = &stack(&t)["items"][0];
        assert_eq!(c0["confidence"], 0.8);
        assert_eq!(c0["why"], "model matches");
        assert_eq!(c0["assessed_by"], "desk-a");
        // Flynn asks about the top one: it goes last and says so
        clock.advance(1000);
        let me = Principal::web_human("flynn", "portal:s-1");
        t.apply_inline(
            &me,
            &json!([{"op": "comment", "id": c, "body": format!("{ASK_PREFIX}How sure?")}]),
            "key-rv-0025",
        )
        .unwrap();
        let s = stack(&t);
        assert_eq!(ids(&s), vec![b.clone(), a.clone(), c.clone()]);
        assert_eq!(s["asked"], 1);
        assert_eq!(s["items"][2]["asked"], true);
        clock.advance(1000);
        // an agent answers by changing the item: it is back in order, not asked
        run(
            &t,
            &agent(),
            json!([{"op": "assess", "id": c, "confidence": 0.85, "reason": "saw the label"}]),
            "key-rv-0026",
        );
        let s = stack(&t);
        assert_eq!(ids(&s), vec![c, b, a]);
        assert_eq!(s["asked"], 0);
    }

    #[test]
    fn an_agent_comment_with_the_ask_prefix_does_not_mark_a_card() {
        let (t, _clock) = tron();
        let a = import(&t, "dev-1", "Synthetic one", "key-rv-0040");
        t.apply_inline(
            &agent(),
            &json!([{"op": "comment", "id": a, "body": format!("{ASK_PREFIX}faked")}]),
            "key-rv-0041",
        )
        .unwrap();
        // a person on the MCP door (not the Portal) is not the Portal writer either
        t.apply_inline(
            &Principal::human("flynn", "mcp-s1"),
            &json!([{"op": "comment", "id": a, "body": format!("{ASK_PREFIX}also faked")}]),
            "key-rv-0042",
        )
        .unwrap();
        let s = stack(&t);
        assert_eq!(s["asked"], 0);
        assert_eq!(s["items"][0]["asked"], false);
    }

    #[test]
    fn a_comment_that_is_not_an_ask_does_not_mark_a_card() {
        let (t, _clock) = tron();
        let a = import(&t, "dev-1", "Synthetic one", "key-rv-0030");
        t.apply_inline(
            &agent(),
            &json!([{"op": "comment", "id": a, "body": "just a note"}]),
            "key-rv-0031",
        )
        .unwrap();
        assert_eq!(stack(&t)["asked"], 0);
    }
}
