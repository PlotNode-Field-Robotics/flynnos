//! FT-1913: the store keeps record payloads on disk, not in memory. Synthetic
//! data only.

use disc::{PayloadSource, Store};
use disc_store_file::{FileStore, Recovery, StoreError, SyncPolicy};
use flynnos_items::model::{Actor, DEVICE_FULL, DeviceActionRec};
use flynnos_items::schema::{KindSpec, LinkType};
use flynnos_items::store::{CounterRng, Stamp};
use flynnos_items::{ItemStore, ManualClock, Schema};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

struct Nothing;

impl Schema for Nothing {
    fn name(&self) -> &str {
        "payloads-test/1"
    }
    fn kinds(&self) -> &[KindSpec] {
        &[]
    }
    fn link_types(&self) -> &[LinkType] {
        &[]
    }
    fn summary_fields(&self) -> &[&str] {
        &[]
    }
}

/// A file store whose next append can be made to fail.
struct Flaky(FileStore, Arc<AtomicBool>);

impl Store for Flaky {
    type Error = StoreError;
    fn len(&self) -> Result<u64, StoreError> {
        self.0.len()
    }
    fn read(&self, seq: u64) -> Result<Option<Vec<u8>>, StoreError> {
        self.0.read(seq)
    }
    fn append_batch(&mut self, batch: &[Vec<u8>]) -> Result<(), StoreError> {
        if self.1.load(SeqCst) {
            return Err(StoreError::Io("no space left".into()));
        }
        self.0.append_batch(batch)
    }
    fn sync(&mut self) -> Result<(), StoreError> {
        self.0.sync()
    }
    fn payload_source(&self) -> Option<Arc<dyn PayloadSource>> {
        self.0.payload_source()
    }
}

fn rec(n: u64) -> DeviceActionRec {
    DeviceActionRec {
        phase: "outcome".into(),
        device: "DV-1".into(),
        action: "run".into(),
        version: 1,
        risk: "SH".into(),
        plan: format!("pl-{n}"),
        args: Some(json!({"command": format!("synthetic command {n}")})),
        args_hash: format!("{n:064x}"),
        why: format!("synthetic reason {n}"),
        hold: format!("h-{n}"),
        fence: n,
        intent: Some(n),
        ok: Some(true),
        code: None,
        summary: Some(format!("synthetic summary {n}")),
        snapshot: None,
        snapshot_hash: None,
    }
}

type Pair = (
    flynnos_items::ItemReader<Flaky>,
    flynnos_items::ItemWriter<Flaky>,
);

fn open(path: &Path, fail: &Arc<AtomicBool>) -> Pair {
    let file = FileStore::open(path, SyncPolicy::Manual, Recovery::Refuse).unwrap();
    ItemStore::open_for_tests(
        Flaky(file, fail.clone()),
        Arc::new(Nothing),
        Arc::new(ManualClock::new(1_800_000_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
}

/// The oldest action is trimmed in the read model and released in the ledger,
/// and still reads back whole.
fn oldest_reads_back(reader: &flynnos_items::ItemReader<Flaky>, records: usize) {
    reader.read_chain(|view, state| {
        assert_eq!(state.len(), records);
        let a = view.device_actions.values().next().unwrap();
        assert!(a.trimmed());
        assert!(state.to_records()[a.seq as usize].payload.is_empty());
        assert_eq!(a.full_rec(state).unwrap(), rec(0));
    });
}

#[test]
fn regression_ft_1913_the_store_reads_released_payloads_back() {
    let dir = std::env::temp_dir().join(format!("items-payloads-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("disc.seg");
    let fail = Arc::new(AtomicBool::new(false));
    let who = Actor {
        agent: "synthetic-agent".into(),
        session: "s-1-payloads".into(),
    };
    let note = |_| -> Value { json!({"interim": 1}) };

    let (reader, writer) = open(&path, &fail);
    for n in 0..DEVICE_FULL + 5 {
        writer
            .device_action(&who, &Stamp::AI_GUESS, rec(n), note)
            .unwrap();
    }
    let records = reader.read_chain(|_, s| s.len());
    oldest_reads_back(&reader, records);

    // a write the disk refuses is cut off again, with nothing read back
    fail.store(true, SeqCst);
    writer
        .device_action(&who, &Stamp::AI_GUESS, rec(9_999), note)
        .unwrap_err();
    oldest_reads_back(&reader, records);

    // a restart starts the same
    drop((reader, writer));
    fail.store(false, SeqCst);
    let (reader, _writer) = open(&path, &fail);
    oldest_reads_back(&reader, records);
    std::fs::remove_dir_all(&dir).unwrap();
}
