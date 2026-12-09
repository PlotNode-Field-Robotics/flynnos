//! RL-42: every `[[bin]]` in `fuzz/Cargo.toml` runs in `.github/workflows/fuzz.yml`,
//! and nothing else does. A fuzz target nobody schedules finds nothing.

use std::collections::BTreeSet;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn bins(cargo_toml: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut in_bin = false;
    for line in cargo_toml.lines().map(str::trim) {
        if line.starts_with('[') {
            in_bin = line == "[[bin]]";
        } else if in_bin && let Some(v) = line.strip_prefix("name = ") {
            out.insert(v.trim_matches('"').to_string());
        }
    }
    out
}

fn matrix(workflow: &str) -> BTreeSet<String> {
    let line = workflow
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("target: ["))
        .expect("the fuzz matrix line `target: [...]` is in fuzz.yml");
    line.trim_start_matches("target: [")
        .trim_end_matches(']')
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

#[test]
fn fuzz_matrix_equals_the_fuzz_crate_bins() {
    let cargo = std::fs::read_to_string(root().join("fuzz/Cargo.toml")).unwrap();
    let flow = std::fs::read_to_string(root().join(".github/workflows/fuzz.yml")).unwrap();
    let (b, m) = (bins(&cargo), matrix(&flow));
    assert!(b.len() >= 8, "found the bins: {b:?}");
    assert_eq!(
        b, m,
        "fuzz/Cargo.toml [[bin]] names and the fuzz.yml matrix differ"
    );
    for name in &b {
        assert!(
            root().join(format!("fuzz/fuzz_targets/{name}.rs")).exists(),
            "{name} has no source file"
        );
    }
}
