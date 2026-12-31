//! What a failed disk write leaves behind (FT-1501), and plans too big for
//! one ledger batch (FT-1503). Synthetic data only.

use disc_store_file::{MemStore, StoreError};
use flynnos_items::schema::{FieldMap, FieldSpec, FieldType, KindSpec, LinkType, Problem};
use flynnos_items::store::{Committed, CounterRng};
use flynnos_items::{Actor, ItemStore, ItemWriter, ManualClock, Schema, Stamp};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};

/// Tasks whose close also sets their status, as a ticket's does.
struct Tasks(Vec<KindSpec>);

impl Tasks {
    fn new() -> Self {
        let status = FieldType::Enum(vec!["todo".into(), "done".into()]);
        Tasks(vec![KindSpec {
            name: "task".into(),
            prefix: "FT".into(),
            parent_kinds: vec![],
            fields: vec![
                FieldSpec::new("title", FieldType::Text { max: 100 }, true, ""),
                FieldSpec::new("status", status, false, ""),
            ],
        }])
    }
}

impl Schema for Tasks {
    fn name(&self) -> &str {
        "batch-limits-test/1"
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.0
    }
    fn link_types(&self) -> &[LinkType] {
        &[]
    }
    fn summary_fields(&self) -> &[&str] {
        &["title"]
    }
    fn close_status(
        &self,
        _: &KindSpec,
        _: &FieldMap,
        _: Option<&str>,
        status: Option<&str>,
    ) -> Result<Option<(String, String)>, Problem> {
        // a create asks this too: only a done status makes an item closed
        Ok((status != Some("todo")).then(|| ("done".into(), "done".into())))
    }
}

/// A store that fails on demand: the append (nothing is stored) or only the
/// sync after it (the batch is stored, but nobody can say so).
#[derive(Clone, Default)]
struct Flaky {
    inner: Arc<Mutex<MemStore>>,
    fail_append: Arc<AtomicBool>,
    fail_sync: Arc<AtomicBool>,
}

impl disc::Store for Flaky {
    type Error = StoreError;
    fn len(&self) -> Result<u64, StoreError> {
        self.inner.lock().unwrap().len()
    }
    fn read(&self, seq: u64) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.lock().unwrap().read(seq)
    }
    fn append_batch(&mut self, batch: &[Vec<u8>]) -> Result<(), StoreError> {
        if self.fail_append.load(SeqCst) {
            return Err(StoreError::Io("no space left".into()));
        }
        self.inner.lock().unwrap().append_batch(batch)
    }
    fn sync(&mut self) -> Result<(), StoreError> {
        if self.fail_sync.load(SeqCst) {
            return Err(StoreError::Io("sync failed".into()));
        }
        Ok(())
    }
}

fn open(s: Flaky) -> ItemWriter<Flaky> {
    ItemStore::open_for_tests(
        s,
        Arc::new(Tasks::new()),
        Arc::new(ManualClock::new(1_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
    .1
}

fn who() -> Actor {
    Actor {
        agent: "a".into(),
        session: "s".into(),
    }
}

fn run(s: &ItemWriter<Flaky>, ops: Value) -> Committed {
    let p = s.plan(&who(), None, &ops).expect("plan");
    s.commit(&who(), &Stamp::AI_GUESS, None, &p, json!({}))
        .expect("commit")
}

fn create(n: usize) -> Value {
    (0..n)
        .map(|_| json!({"op":"create","kind":"task","fields":{"title":"t","status":"todo"}}))
        .collect()
}

fn a_failed_write_leaves_the_chain_as_stored(append: bool) {
    let disk = Flaky::default();
    let s = open(disk.clone());
    let first = run(&s, create(1));
    let head = s.head().unwrap();
    let chain = s.read_chain(|_, st| st.clone());

    let p = s.plan(&who(), None, &create(2)).unwrap();
    let fail = if append {
        &disk.fail_append
    } else {
        &disk.fail_sync
    };
    fail.store(true, SeqCst);
    let f = s
        .commit(&who(), &Stamp::AI_GUESS, None, &p, json!({}))
        .unwrap_err();
    assert!(f.unknown, "{f:?}");
    // every read of the chain stops at the last batch known to be stored
    assert_eq!(s.head().unwrap(), head);
    assert!(s.read_chain(|_, st| *st == chain));
    assert!(s.receipt_for(first.no).is_some());
    assert!(s.receipt_for(first.no + 1).is_none());
    // and writing stays stopped, even once the disk works again
    fail.store(false, SeqCst);
    let p = s.plan(&who(), None, &create(1)).unwrap();
    let f = s
        .commit(&who(), &Stamp::AI_GUESS, None, &p, json!({}))
        .unwrap_err();
    assert_eq!(f.code, "unavailable");
    assert_eq!(s.head().unwrap(), head);
    drop(s);

    // a restart finds that chain, or one that continues it
    let again = open(disk);
    again.read_chain(|_, st| {
        assert_eq!(&st.to_records()[..chain.len()], &chain.to_records()[..]);
        assert_eq!(st.len() > chain.len(), !append);
    });
    run(&again, create(1));
}

#[test]
fn a_batch_that_was_not_stored_is_not_in_the_chain() {
    a_failed_write_leaves_the_chain_as_stored(true);
}

#[test]
fn a_batch_whose_sync_failed_is_not_in_the_chain_until_a_restart() {
    a_failed_write_leaves_the_chain_as_stored(false);
}

fn close_each(from: usize, to: usize) -> Value {
    let ids: Vec<String> = (from..=to).map(|i| format!("FT-{i}")).collect();
    json!([{"op":"for_each","values":ids,
        "template":{"op":"close","id":"{value}","expected_version":"v:1"}}])
}

#[test]
fn a_plan_over_the_record_limit_is_refused_when_planned() {
    let s = open(Flaky::default());
    for _ in 0..3 {
        run(&s, create(50));
    }
    // a close is two records here (the status, then the close)
    let e = s.plan(&who(), None, &close_each(1, 128)).unwrap_err();
    assert_eq!(e.problems.len(), 1, "{e:?}");
    let p = e.problems[0].to_json();
    assert_eq!(p["code"], "too_many");
    assert_eq!((&p["got"], &p["limit"]), (&json!(256), &json!(254)));
    assert_eq!(p["ops_per_plan"], 127);
    // comments that ride along count too
    let e = s
        .plan_as(&who(), false, None, &close_each(1, 100), 100)
        .unwrap_err();
    let p = e.problems[0].to_json();
    assert_eq!((&p["got"], &p["ops_per_plan"]), (&json!(300), &json!(84)));
    s.plan_as(&who(), false, None, &close_each(1, 84), 84)
        .unwrap();
    // the biggest plan that is let through commits: 254 records, the
    // journal record and the seal
    assert_eq!(run(&s, close_each(1, 127)).count, 256);
}

#[test]
fn a_where_over_the_record_limit_comes_back_split_and_each_part_commits() {
    let s = open(Flaky::default());
    for _ in 0..5 {
        run(&s, create(50));
    }
    let close = |w: &Value| json!([{"op":"close","where":w}]);
    let split_of = |w: Value| {
        let e = s.plan(&who(), None, &close(&w)).unwrap_err();
        let p = e.problems[0].to_json();
        assert_eq!(p["code"], "too_many", "{p}");
        assert_eq!(p["path"], "/ops/0/where");
        p["split"].as_array().unwrap().clone()
    };
    // over 200 items: the ready parts fit the record limit as well
    let parts = split_of(json!({"kinds":["task"]}));
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0]["ids"].as_array().unwrap().len(), 127);
    // 200 or fewer items, too many records
    let ids: Vec<String> = (1..=150).map(|i| format!("FT-{i}")).collect();
    let parts = split_of(json!({"kinds":["task"],"ids":ids}));
    assert_eq!(parts.len(), 2);
    for w in &parts {
        run(&s, close(w));
    }
    let closed = s.read(|v, _| v.items.values().filter(|i| i.closed.is_some()).count());
    assert_eq!(closed, 150);
}
