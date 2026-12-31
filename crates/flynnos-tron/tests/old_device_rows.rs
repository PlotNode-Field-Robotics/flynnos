//! The read model keeps only the newest device actions whole (FT-1913): what
//! is asked about an older one is read back from the ledger and is the same.

use disc_store_file::MemStore;
use flynnos_items::TestSchema;
use flynnos_items::model::DEVICE_FULL;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_tron::{Plugins, Principal, Tron, TronConfig};
use std::sync::Arc;

#[test]
fn regression_ft_1913_an_old_job_reads_the_same_after_it_is_trimmed() {
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig::default(),
        Arc::new(ManualClock::new(10_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let who = Principal::mcp("claude", "s1");
    let no = tron
        .sent_intent(&who, "DV-1", "shell.run", "echo synthetic", "a first look")
        .unwrap();
    tron.sent_outcome(&who, no, Some(true), "it said synthetic");
    let before = tron.device_job(no).expect("a job");
    assert_eq!(before.command, "echo synthetic");
    assert_eq!(before.why, "a first look");
    assert_eq!(before.summary.as_deref(), Some("it said synthetic"));

    let mut newest = no;
    for n in 0..DEVICE_FULL {
        newest = tron
            .sent_intent(&who, "DV-1", "shell.run", &format!("echo {n}"), "filler")
            .unwrap();
    }
    let (old, new) = tron.reader().read(|v, _| {
        (
            v.device_actions[&no].clone(),
            v.device_actions[&newest].clone(),
        )
    });
    assert!(old.trimmed && old.rec.args.is_none() && old.rec.why.is_empty());
    assert!(!new.trimmed && new.rec.args.is_some());
    assert_eq!(tron.device_job(no), Some(before));
}
