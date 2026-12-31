//! "Said today" for the Portal (FT-1913, design 5.4): the daemon's side of
//! `GET /api/v1/said`.
//!
//! One row per comment recorded today (the home zone's day) that keeps the
//! person's words, newest first: `comment`, `item`, `title`, `said_at`,
//! `label`, `words`, and `qs` (`n`, `q`, `rec`, `choice`, `followed`) where
//! the question was recorded. The label is the newest `label_of` receipt for
//! that comment, else the one it was recorded with. Comments on a voided item
//! or on a hidden kind (people, RL-53) are left out. Read only: a yes or a
//! wrong is written by `confirm_said` / `dispute_said` on the command route.

use crate::portal_find::{HIDDEN_KINDS, TITLE_FIELDS, clip, plain_str};
use flynnos_items::ids::display;
use flynnos_items::model::{Comment, View};
use flynnos_items::schema::Schema;
use flynnos_items::store::ItemReader;
use flynnos_platform::HomeZone;
use flynnos_portal_api::SaidSource;
use flynnos_tron::said::MAX_WORDS_CHARS;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The most rows one answer holds. A day's tap sends one op per row, so this
/// stays under the command envelope's limit.
const MAX_ROWS: usize = 100;
const MAX_TITLE: usize = 120;

/// The day's answers over the store's read model.
pub struct StoreSaid<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    reader: ItemReader<S>,
    zone: HomeZone,
}

impl<S: disc::Store> StoreSaid<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(reader: ItemReader<S>, zone: HomeZone) -> Self {
        StoreSaid { reader, zone }
    }
}

impl<S: disc::Store + Send + Sync + 'static> SaidSource for StoreSaid<S>
where
    S::Error: std::fmt::Debug,
{
    fn today(&self) -> Value {
        let schema = self.reader.schema().clone();
        self.reader.read(|v, now| day(v, &*schema, &self.zone, now))
    }
}

/// Entry `at` of receipt list `key` of write `rc`.
fn entry<'a>(v: &'a View, rc: u64, key: &str, at: u64) -> Option<&'a Value> {
    v.journal
        .get(&rc)?
        .blob
        .get(key)?
        .as_array()?
        .iter()
        .find(|e| e["at"].as_u64() == Some(at))
}

/// The newest label each comment was given after writes `from` on. A receipt
/// holds one `{to, label}` or, for a day's tap, a list of them.
// needs lane 6A: it writes `label_of`
fn labels(v: &View, from: u64) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (_, j) in v.journal.range(from..) {
        let Some(l) = j.blob.get("label_of") else {
            continue;
        };
        let many = l.as_array().map(Vec::as_slice);
        for e in many.unwrap_or(std::slice::from_ref(l)) {
            if let (Some(to), Some(label)) = (e["to"].as_str(), e["label"].as_str()) {
                out.insert(to.to_owned(), label.to_owned());
            }
        }
    }
    out
}

/// His words: the receipt's, or the `span` of a plain comment's body.
fn words<'a>(said: &'a Value, body: &'a str) -> Option<&'a str> {
    if let Some(w) = said["words"].as_str() {
        return Some(w);
    }
    let at = |i: usize| usize::try_from(said["span"][i].as_u64()?).ok();
    body.get(at(0)?..at(1)?)
}

fn questions(ask: &Value, said: &Value) -> Vec<Value> {
    let none = Vec::new();
    ask["qs"]
        .as_array()
        .unwrap_or(&none)
        .iter()
        .filter_map(|q| {
            let a = said["answers"]
                .as_array()?
                .iter()
                .find(|a| a["n"] == q["n"])?;
            Some(json!({"n": q["n"], "q": q["q"], "rec": q["rec"],
                "choice": a["choice"], "followed": a["followed"]}))
        })
        .collect()
}

fn title(v: &View, schema: &dyn Schema, id: u64) -> Option<String> {
    let it = v.items.get(&id)?;
    if schema.hidden_unless(it).is_some() {
        return None;
    }
    let spec = schema.kind(&it.kind)?;
    TITLE_FIELDS
        .iter()
        .find_map(|f| plain_str(spec, it, f))
        .map(|t| clip(t, MAX_TITLE))
}

fn day(v: &View, schema: &dyn Schema, zone: &HomeZone, now: i64) -> Value {
    let today = zone.date(now);
    // a comment's place in its write is counted from the write's first
    let mut todays: Vec<&Comment> = v
        .comments
        .values()
        .flatten()
        .filter(|c| zone.date(c.meta.t) == today)
        .filter(|c| {
            v.journal
                .get(&c.meta.rc)
                .is_some_and(|j| j.blob.get("said").is_some())
        })
        .collect();
    todays.sort_by_key(|c| c.no);
    let mut first: BTreeMap<u64, u64> = BTreeMap::new();
    for c in &todays {
        first.entry(c.meta.rc).or_insert(c.no);
    }
    let relabelled = labels(v, first.keys().next().copied().unwrap_or(u64::MAX));
    let (mut rows, mut total, mut open) = (Vec::new(), 0usize, 0usize);
    for c in todays.iter().rev() {
        let shown = v
            .items
            .get(&c.item)
            .is_some_and(|i| !i.voided && !HIDDEN_KINDS.contains(&i.kind.as_str()));
        let Some(at) = first.get(&c.meta.rc).map(|f| c.no - f) else {
            continue;
        };
        let Some(said) = entry(v, c.meta.rc, "said", at).filter(|_| shown) else {
            continue;
        };
        let Some(words) = words(said, &c.body) else {
            continue;
        };
        let id = format!("cm-{}", c.no);
        let label = relabelled
            .get(&id)
            .map(String::as_str)
            .or_else(|| said["label"].as_str())
            .unwrap_or("relayed");
        total += 1;
        if matches!(label, "relayed" | "relayed_form_yes") {
            open += 1;
        }
        if rows.len() == MAX_ROWS {
            continue;
        }
        let mut row = json!({"comment": id, "item": display(c.item),
            "title": title(v, schema, c.item), "said_at": said["said_at"],
            "label": label, "words": clip(words, MAX_WORDS_CHARS)});
        if let Some(ask) = entry(v, c.meta.rc, "ask", at) {
            row["qs"] = questions(ask, said).into();
        }
        rows.push(row);
    }
    let more = total > rows.len();
    json!({"day": today, "total": total, "open": open, "more": more, "rows": rows})
}

#[cfg(test)]
mod tests {
    use super::*;
    use disc_store_file::MemStore;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_tron::interim::Done;
    use flynnos_tron::{Principal, Tron, TronConfig};
    use std::sync::Arc;

    const NOW: i64 = 1_800_000_000_000;

    struct Rig {
        tron: Tron<MemStore>,
        clock: Arc<ManualClock>,
    }

    // TRON's one-writer scan reads each file alone, so the boot is marked
    #[cfg(test)]
    fn rig() -> Rig {
        let clock = Arc::new(ManualClock::new(NOW));
        let tron = Tron::boot(
            MemStore::new(),
            flynnos_mcp::default_plugins(&HomeZone::default()).unwrap(),
            TronConfig::default(),
            clock.clone(),
            Arc::new(CounterRng::default()),
        )
        .unwrap();
        Rig { tron, clock }
    }

    fn agent() -> Principal {
        Principal::mcp("desk-a", "desk-a-s1")
    }

    fn person() -> Principal {
        Principal::web_human("flynn", "portal:s-said-1")
    }

    impl Rig {
        fn apply(&self, who: &Principal, ops: Value, key: &str) -> bool {
            matches!(self.tron.apply_inline(who, &ops, key), Ok(Done::Applied(_)))
        }

        /// A ticket and two relayed answers on it.
        fn two_answers(&self) {
            let ticket = json!([{"op": "create", "kind": "task",
                "fields": {"title": "Synthetic shed"}}]);
            let Ok(Done::Applied(made)) = self.tron.apply_inline(&agent(), &ticket, "k-said-0001")
            else {
                panic!("the ticket is made");
            };
            let id = display(made.committed.created[0].0);
            for (n, q) in [(2, "Keep the old light?"), (3, "Paint it grey?")] {
                assert!(self.apply(
                    &agent(),
                    json!([{"op": "relay_answer", "about": id.as_str(),
                        "qs": [{"n": 1, "q": q, "rec": "yes"}],
                        "answers": [{"n": 1, "choice": "yes"}],
                        "words": "yes do that", "said_at": "2027-01-14T23:00"}]),
                    &format!("k-said-000{n}"),
                ));
            }
        }

        fn read(&self) -> Value {
            StoreSaid::new(self.tron.reader(), HomeZone::default()).today()
        }

        fn head(&self) -> Option<(u64, String)> {
            self.tron.reader().head()
        }
    }

    fn yes(row: &Value) -> Value {
        json!({"op": "confirm_said", "to": row["comment"]})
    }

    #[test]
    fn todays_answers_come_newest_first_and_tomorrow_they_are_gone() {
        let r = rig();
        r.two_answers();
        let day = r.read();
        assert_eq!(
            (day["total"].as_u64(), day["open"].as_u64()),
            (Some(2), Some(2))
        );
        assert_eq!(day["rows"][0]["qs"][0]["q"], "Paint it grey?");
        assert_eq!(day["rows"][0]["qs"][0]["choice"], "yes");
        assert_eq!(day["rows"][0]["label"], "relayed");
        assert_eq!(day["rows"][0]["title"], "Synthetic shed");
        assert_eq!(day["rows"][1]["item"], day["rows"][0]["item"]);
        r.clock.advance(2 * 86_400_000);
        assert_eq!(r.read()["total"], 0);
    }

    // needs lane 6A (confirm_said, dispute_said) for the three tests below
    #[test]
    fn one_tap_writes_once_and_a_retry_writes_nothing() {
        let r = rig();
        r.two_answers();
        let ops = json!([yes(&r.read()["rows"][0])]);
        assert!(r.apply(&person(), ops.clone(), "k-said-yes-1"));
        let head = r.head();
        assert!(matches!(
            r.tron.apply_inline(&person(), &ops, "k-said-yes-1"),
            Ok(Done::Replay { .. })
        ));
        assert_eq!(r.head(), head);
        let day = r.read();
        assert_eq!(day["rows"][0]["label"], "owner_confirmed");
        assert_eq!(day["rows"][1]["label"], "relayed");
        assert_eq!(day["open"], 1);
    }

    #[test]
    fn one_tap_confirms_the_whole_day_and_wrong_marks_it_disputed() {
        let r = rig();
        r.two_answers();
        let rows = r.read()["rows"].clone();
        assert!(r.apply(
            &person(),
            json!([yes(&rows[0]), yes(&rows[1])]),
            "k-said-day-1"
        ));
        let day = r.read();
        assert_eq!(day["open"], 0);
        assert_eq!(day["rows"][1]["label"], "owner_confirmed");
        assert!(r.apply(
            &person(),
            json!([{"op": "dispute_said", "to": rows[1]["comment"]}]),
            "k-said-no-1"
        ));
        assert_eq!(r.read()["rows"][1]["label"], "disputed");
        assert_eq!(r.read()["rows"][0]["label"], "owner_confirmed");
    }

    #[test]
    fn an_agent_cannot_say_yes() {
        let r = rig();
        r.two_answers();
        let head = r.head();
        let ops = json!([yes(&r.read()["rows"][0])]);
        assert!(!r.apply(&agent(), ops, "k-said-agent-1"));
        assert_eq!(r.head(), head);
    }
}
