//! One writer, checked on the sources (kernel spec §2.1).
//!
//! The type system already keeps writes in TRON: the only way to get an
//! `ItemWriter` is `ItemStore::open`, and `Tron` keeps the one it takes. This
//! test fails the build if any crate outside the kernel names the writer,
//! opens an item store itself, or appends to a DISC ledger directly.
//!
//! Allowed: `flynnos-items` (the store), `flynnos-tron` (the kernel), the
//! `disc*` crates (the ledger), `flynnosd/src/archive.rs` (import restores a
//! whole ledger into an empty data dir; it never appends to a live one),
//! `flynnos-junk` (builds junk ledgers in memory to attack the parsers; never
//! a box's ledger), and test code (`tests/`, `benches/`, `examples/`, and
//! everything from a file's first `#[cfg(test)]` on).

use std::path::{Path, PathBuf};

/// Names that can only be used to write.
const FORBIDDEN: &[&str] = &[
    "ItemWriter",
    "ItemStore::open",
    "disc::append",
    "append_in_place",
    "disc::persist",
    "persist_new",
];

fn allowed(rel: &str) -> bool {
    let crate_dir = rel.split('/').nth(1).unwrap_or("");
    rel.starts_with("crates/")
        && (crate_dir == "flynnos-items"
            || crate_dir == "flynnos-tron"
            || crate_dir == "flynnos-junk"
            || crate_dir.starts_with("disc"))
        || rel == "crates/flynnosd/src/archive.rs"
        || ["/tests/", "/benches/", "/examples/", "/kani/"]
            .iter()
            .any(|d| rel.contains(d))
}

/// The offending lines of one source file (`rel` is its path from the
/// workspace root).
fn scan(rel: &str, src: &str) -> Vec<String> {
    if allowed(rel) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (n, line) in src.lines().enumerate() {
        if line.trim_start().starts_with("#[cfg(test)]") {
            break;
        }
        let code = line.split("//").next().unwrap_or("");
        let disc_use = code.contains("use disc::")
            && ["append", "persist"].iter().any(|w| {
                code.split(|c: char| !c.is_alphanumeric() && c != '_')
                    .any(|t| t == *w)
            });
        if disc_use || FORBIDDEN.iter().any(|f| code.contains(f)) {
            out.push(format!("{rel}:{}: {}", n + 1, line.trim()));
        }
    }
    out
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn nothing_outside_the_kernel_can_write() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for top in ["crates", "tools"] {
        rust_files(&root.join(top), &mut files);
    }
    assert!(files.len() > 50, "the scan found the sources");
    let mut bad = Vec::new();
    for f in &files {
        let rel = f
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let src = std::fs::read_to_string(f).unwrap();
        bad.extend(scan(&rel, &src));
    }
    assert!(
        bad.is_empty(),
        "only flynnos-tron may write; these lines can write:\n{}",
        bad.join("\n")
    );
}

#[test]
fn a_write_added_to_the_mcp_server_is_caught() {
    let planted = "use flynnos_items::store::ItemStore;\nlet (r, w) = ItemStore::open(s, schema, c, g)?;\nw.comment(&a, &st, 1, \"x\", j);\n";
    assert_eq!(scan("crates/flynnos-mcp/src/writes.rs", planted).len(), 1);
    let planted = "fn sneak(w: &flynnos_items::store::ItemWriter<S>) {}";
    assert_eq!(scan("crates/flynnos-mcp/src/core.rs", planted).len(), 1);
    let planted = "use disc::{Ctx, Draft, append};";
    assert_eq!(scan("crates/flynnosd/src/daemon.rs", planted).len(), 1);
    // the same code is fine in the kernel and in tests
    assert!(scan("crates/flynnos-tron/src/lib.rs", planted).is_empty());
    assert!(scan("crates/flynnos-mcp/tests/tools.rs", planted).is_empty());
    // and test modules at the end of a file are skipped
    assert!(
        scan(
            "crates/flynnosd/src/store.rs",
            "#[cfg(test)]\nuse disc::{append};"
        )
        .is_empty()
    );
}
