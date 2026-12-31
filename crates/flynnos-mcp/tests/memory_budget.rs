//! The memory budget (FT-1913): a synthetic ledger of today's size and mix,
//! and a ceiling on what each big holder keeps.
//!
//! A program of its own, not a module of `it`: at full size it takes hundreds
//! of MB. A normal run builds a tenth of the ledger and holds it to a tenth of
//! each budget; `FLYNNOS_BUDGET_FULL=1` builds all of it:
//!
//! `FLYNNOS_BUDGET_FULL=1 cargo test --release -p flynnos-mcp --test memory_budget -- --nocapture`
//!
//! The figures are the `bytes` of `memory_breakdown.holders` (`get @system`):
//! the size of the text kept, not of the memory around it. They catch a holder
//! that starts to keep more per record.

use disc_store_file::MemStore;
use flynnos_items::model::{Actor, DeviceActionRec};
use flynnos_items::rec::WriteRec;
use flynnos_items::store::{CounterRng, ItemStore, ManualClock, Stamp};
use flynnos_tron::Plugins;
use serde_json::{Map, Value, json};
use std::sync::Arc;

// ---------------------------------------------------------------------------
// BUDGETS, at full size, in bytes: the first full run (macOS arm64,
// 2026-12-30, a0aedafa) plus 10%. A change that keeps less lowers its figure.
// Device actions: measured again since old rows drop their long texts.
// ---------------------------------------------------------------------------
// Ledger payloads are read from the store (FT-1913): only the newest record
// holds its text, and the tenth of this figure is room for it.
const LEDGER_RECORDS_BYTES: u64 = 1_000;
// What the records cost apart from their text, the `heap_bytes` estimate:
// compact rows and indexes, 25,248,704 bytes for 146,995 records, plus 10%.
// It was 80,784,352 before (FT-1913).
const LEDGER_RECORDS_HEAP_BYTES: u64 = 27_773_574;
const JOURNAL_ENTRIES_BYTES: u64 = 6_347_380;
const DEVICE_ACTIONS_BYTES: u64 = 4_672_008;
/// At a tenth of the size: the newest rows keep their long texts, and that
/// number does not shrink with the ledger, so a tenth of the figure above is
/// too little. Measured, plus 10%.
const DEVICE_ACTIONS_TENTH_BYTES: u64 = 1_437_293;
const ITEMS_BYTES: u64 = 4_089_063;
const COMMENTS_BYTES: u64 = 2_244_000;
const ARTICLES_BYTES: u64 = 389_873;

// Today's counts (2026-12).
const TASKS: usize = 2_000;
const STATUS_UPDATES: usize = 250;
const READINGS: usize = 1_200;
const ARTICLES: usize = 115;
const COMMENTS: usize = 6_800;
const DEVICE_ACTIONS: usize = 34_500;
/// Writes of a journal entry alone, to bring the ledger to about 147,000
/// records.
const JOURNAL_ONLY: usize = 6_200;

fn text(n: usize, len: usize) -> String {
    let mut s = format!("synthetic {n} ");
    while s.len() < len {
        s.push_str("lorem ipsum dolor sit amet ");
    }
    s.truncate(len);
    s
}

fn note(n: usize) -> Value {
    json!({"interim": 1, "key": format!("k-budget-{n:08}"), "hash": format!("{n:064x}")})
}

#[test]
fn regression_ft_1913_holders_stay_within_budget() {
    let full = std::env::var_os("FLYNNOS_BUDGET_FULL").is_some();
    let scale = if full { 1 } else { 10 };
    let mut builder = Plugins::builder();
    builder
        .add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
        .unwrap();
    builder.add(flynnos_codex::plugin()).unwrap();
    let schema = builder.build().schema().clone();
    let (reader, writer) = ItemStore::open_for_tests(
        MemStore::new(),
        schema,
        Arc::new(ManualClock::new(1_800_000_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let who = Actor {
        agent: "synthetic-agent".into(),
        session: "s-1-budget".into(),
    };
    let stamp = Stamp::AI_GUESS;

    let mut writes = 0;
    let mut ids = Vec::new();
    let mut create = |kind: &str, prefix: &str, no: u64, fields: Value| {
        let id = flynnos_items::ids::make_id(prefix, no).unwrap();
        let rec = WriteRec::Create {
            id,
            kind: kind.into(),
            fields: fields.as_object().cloned().unwrap_or_else(Map::new),
            parent: None,
            links: Vec::new(),
        };
        writes += 1;
        writer
            .commit_checked::<()>(
                &who,
                &stamp,
                1_800_000_000_000,
                &[rec],
                |_| Ok(()),
                |_, _| note(writes),
            )
            .unwrap_or_else(|e| panic!("create {kind} {no}: {e:?}"));
        id
    };
    let mut tasks = 0;
    for (count, len) in [(TASKS, 1_200), (STATUS_UPDATES, 2_000), (READINGS, 150)] {
        for _ in 0..count / scale {
            tasks += 1;
            let fields =
                json!({"title": text(tasks as usize, 60), "body": text(tasks as usize, len)});
            ids.push(create("task", "FT", tasks, fields));
        }
    }
    for n in 1..=(ARTICLES / scale) as u64 {
        let fields = json!({"title": text(n as usize, 60), "body": text(n as usize, 3_000)});
        create("article", "CDX", n, fields);
    }
    for n in 0..COMMENTS / scale {
        writer
            .comment(&who, &stamp, ids[n % ids.len()], &text(n, 300), note(n))
            .unwrap();
    }
    for n in 0..DEVICE_ACTIONS / scale {
        let rec = DeviceActionRec {
            phase: "outcome".into(),
            device: "DV-1".into(),
            action: "run".into(),
            version: 1,
            risk: "SH".into(),
            plan: format!("pl-{n}"),
            args: Some(json!({"command": text(n, 120)})),
            args_hash: format!("{n:064x}"),
            why: text(n, 60),
            hold: format!("h-{n}"),
            fence: n as u64,
            intent: Some(n as u64),
            ok: Some(true),
            code: None,
            summary: Some(text(n, 140)),
            snapshot: None,
            snapshot_hash: None,
        };
        writer
            .device_action(&who, &stamp, rec, |_| note(n))
            .unwrap();
    }
    for n in 0..JOURNAL_ONLY / scale {
        writer.journal_only(&who, &stamp, note(n)).unwrap();
    }

    let held = reader.read_chain(flynnos_mcp::core::memory_holders);
    println!("memory budget, 1/{scale} of today's size: {held:#}");
    if let Some(m) = recognizer::memory::ProcessMemory::of_this_process() {
        println!("process: {:#}", m.json());
    }
    if let Some(a) = recognizer::memory::allocator() {
        println!("allocator: {a:#}");
    }

    // the ledger really has the size the budgets are for
    let records = held["ledger_records"]["count"].as_u64().unwrap();
    let want = 147_000 / scale as u64;
    assert!(records.abs_diff(want) < want / 50, "{records} records");
    for (name, budget) in [
        ("ledger_records", LEDGER_RECORDS_BYTES),
        ("journal_entries", JOURNAL_ENTRIES_BYTES),
        ("device_actions", DEVICE_ACTIONS_BYTES),
        ("items", ITEMS_BYTES),
        ("comments", COMMENTS_BYTES),
        ("articles", ARTICLES_BYTES),
    ] {
        let bytes = held[name]["bytes"].as_u64().unwrap();
        let budget = match name {
            "device_actions" if !full => DEVICE_ACTIONS_TENTH_BYTES,
            _ => budget / scale as u64,
        };
        assert!(bytes > 0, "{name}: nothing counted");
        assert!(bytes <= budget, "{name}: {bytes} bytes, budget {budget}");
    }
    let heap = held["ledger_records"]["heap_bytes"].as_u64().unwrap();
    let budget = LEDGER_RECORDS_HEAP_BYTES / scale as u64;
    assert!(
        heap <= budget,
        "ledger_records: {heap} heap, budget {budget}"
    );
}
