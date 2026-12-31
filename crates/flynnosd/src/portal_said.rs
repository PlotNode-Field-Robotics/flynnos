//! "Said today" for the Portal (FT-1913, design 5.4): the daemon's side of
//! `GET /api/v1/said`.
//!
//! One row per comment that keeps the person's words, newest first: every
//! answer not yet judged, however old, and whatever was recorded or judged
//! today (the home zone's day), a `standing` one included. A row has
//! `comment`, `item`, `title`, `said_at`, `label`, `words` (whole), `hash`
//! (of what is shown; a yes sends it back), and `qs` (`n`, `q`, `rec`,
//! `choice`, `followed`) where the question was recorded. The
//! label is the one last given on the Portal, else the one it was recorded
//! with. Comments on a voided item or on a hidden kind (people, RL-53) are
//! left out. Read only: a yes or a wrong is written by `confirm_said` /
//! `dispute_said` on the command route.

use crate::portal_find::{HIDDEN_KINDS, TITLE_FIELDS, clip, plain_str};
use flynnos_items::ids::display;
use flynnos_items::model::{Comment, View};
use flynnos_items::schema::Schema;
use flynnos_items::store::ItemReader;
use flynnos_platform::HomeZone;
use flynnos_portal_api::SaidSource;
use flynnos_tron::said::{ask_entry, owner_labels, shown};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The most rows one answer holds, the unjudged ones first. One tap sends one
/// op per row, so this stays under the command envelope's limit.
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

/// The comments he was given a label for today.
fn judged_today(v: &View, zone: &HomeZone, today: &str) -> BTreeSet<String> {
    v.journal
        .values()
        .filter(|j| zone.date(j.meta.t) == today)
        .filter_map(|j| j.blob.get("label_of")?["to"].as_str())
        .map(str::to_owned)
        .collect()
}

/// The place in `ops` of a yes that does not say what was shown. The command
/// route refuses it, so no tap covers text the page did not send.
pub(crate) fn unbound_yes(ops: &Value) -> Option<usize> {
    ops.as_array()?
        .iter()
        .position(|o| o["op"] == "confirm_said" && !o["hash"].is_string())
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

/// Still waiting for his yes or wrong.
fn unjudged(label: &str) -> bool {
    matches!(label, "relayed" | "relayed_form_yes")
}

fn day(v: &View, schema: &dyn Schema, zone: &HomeZone, now: i64) -> Value {
    let today = zone.date(now);
    let mut kept: Vec<&Comment> = v
        .comments
        .values()
        .flatten()
        .filter(|c| {
            v.journal
                .get(&c.meta.rc)
                .is_some_and(|j| j.blob.get("said").is_some())
        })
        .collect();
    kept.sort_by_key(|c| c.no);
    // a comment's place in its write is counted from the write's first
    let mut first: BTreeMap<u64, u64> = BTreeMap::new();
    for c in &kept {
        first.entry(c.meta.rc).or_insert(c.no);
    }
    let labels = owner_labels(v);
    let judged = judged_today(v, zone, &today);
    let mut found = Vec::new();
    for c in kept.iter().rev() {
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
        let id = format!("cm-{}", c.no);
        let label = labels
            .get(&c.no)
            .map(String::as_str)
            .or_else(|| said["label"].as_str())
            .unwrap_or("relayed");
        let open = unjudged(label);
        if !(open || zone.date(c.meta.t) == today || judged.contains(&id)) {
            continue;
        }
        // an answer to a round asked earlier: the questions are on that ask
        let ask = match said["to"].as_str() {
            Some(to) => to
                .strip_prefix("cm-")
                .and_then(|n| n.parse().ok())
                .and_then(|n| ask_entry(v, n)),
            None => entry(v, c.meta.rc, "ask", at).cloned(),
        };
        if let Some(seen) = shown(said, ask.as_ref(), &c.body) {
            found.push((open, *c, said, label.to_owned(), seen));
        }
    }
    let total = found.len();
    let open = found.iter().filter(|f| f.0).count();
    // the unjudged get the places first, then the list is newest first again
    found.sort_by_key(|f| !f.0);
    found.truncate(MAX_ROWS);
    found.sort_by_key(|f| std::cmp::Reverse(f.1.no));
    let rows: Vec<Value> = found
        .into_iter()
        .map(|(_, c, said, label, seen)| {
            // a form or a standing yes may carry no clock time of his
            let said_at = said["said_at"].as_str().map_or_else(
                || zone.format(c.meta.t).chars().take(16).collect(),
                str::to_owned,
            );
            let mut row = json!({"comment": format!("cm-{}", c.no), "item": display(c.item),
                "title": title(v, schema, c.item), "said_at": said_at,
                "label": label, "words": seen.words, "hash": seen.hash});
            if !seen.qs.is_empty() {
                row["qs"] = seen.qs.into();
            }
            row
        })
        .collect();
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

        /// A ticket he made on the Portal and two relayed answers on it.
        fn two_answers(&self) {
            let ticket = json!([{"op": "create", "kind": "task",
                "fields": {"subject": "Synthetic shed"}}]);
            let Ok(Done::Applied(made)) = self.tron.apply_inline(&person(), &ticket, "k-said-0001")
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
        json!({"op": "confirm_said", "to": row["comment"], "hash": row["hash"]})
    }

    #[test]
    fn long_words_are_sent_whole() {
        let r = rig();
        r.two_answers();
        let id = r.read()["rows"][0]["item"].clone();
        let words = format!("{}and wipe the old disk", "synthetic words ".repeat(40));
        let body = format!("Flynn 2027-01-14 23:00: \"{words}\"");
        assert!(r.apply(
            &agent(),
            json!([{"op": "comment", "id": id, "body": body}]),
            "k-said-long-1"
        ));
        assert_eq!(r.read()["rows"][0]["words"], words.as_str());
    }

    #[test]
    fn a_yes_to_other_text_than_the_ledgers_is_not_written() {
        let r = rig();
        r.two_answers();
        let rows = r.read()["rows"].clone();
        let head = r.head();
        // the other row's hash stands for text this comment does not hold
        let ops = json!([{"op": "confirm_said", "to": rows[0]["comment"],
            "hash": rows[1]["hash"]}]);
        assert!(!r.apply(&person(), ops, "k-said-swap-1"));
        assert_eq!(r.head(), head);
        assert_eq!(r.read()["rows"][0]["label"], "relayed");
    }

    #[test]
    fn a_yes_without_the_hash_is_turned_away_at_the_door() {
        let bare = json!([{"op": "dispute_said", "to": "cm-1"},
            {"op": "confirm_said", "to": "cm-2"}]);
        assert_eq!(unbound_yes(&bare), Some(1));
        let bound = json!([{"op": "confirm_said", "to": "cm-2", "hash": "0a"}]);
        assert_eq!(unbound_yes(&bound), None);
    }

    #[test]
    fn an_unjudged_answer_stays_until_he_judges_it() {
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
        // two days on, both are still asked
        r.clock.advance(2 * 86_400_000);
        let day = r.read();
        assert_eq!(
            (day["total"].as_u64(), day["open"].as_u64()),
            (Some(2), Some(2))
        );
        // a judged one stays for that day, then is gone
        assert!(r.apply(&person(), json!([yes(&day["rows"][0])]), "k-said-late-1"));
        assert_eq!(r.read()["total"], 2);
        r.clock.advance(86_400_000);
        let day = r.read();
        assert_eq!(
            (day["total"].as_u64(), day["open"].as_u64()),
            (Some(1), Some(1))
        );
        assert_eq!(day["rows"][0]["qs"][0]["q"], "Keep the old light?");
    }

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
