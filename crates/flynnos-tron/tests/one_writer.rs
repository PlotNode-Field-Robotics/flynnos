//! One writer: the source check behind the type guarantee (kernel spec §2.1).
//!
//! The guarantee itself is in the types: `ItemStore::open` accepts only
//! `flynnos_tron::KernelKey`, which only this crate can construct, and
//! `Tron` keeps the one writer it makes. The test-only doors
//! (`ItemStore::open_for_tests`, the `conformance` accessors) sit behind
//! features that only dev-dependencies may enable. This test keeps it that
//! way: it fails if any crate outside the kernel names a way to write, or if
//! a manifest turns a test-only feature on for a normal build.
//!
//! Allowed to write: `flynnos-items` (the store), `flynnos-tron` (the kernel),
//! the `disc*` crates (the ledger), `flynnosd/src/archive.rs` (import restores
//! a whole ledger into an empty data dir), `flynnos-junk` (builds junk
//! ledgers in memory to attack the parsers). Allowed to start the kernel
//! (`Tron::boot`): `flynnosd`'s daemon and the `flynnos-mcp` binary, each
//! under a data-dir lock. Exempt: the `tests/`, `benches/` and `examples/`
//! directories of a crate and items marked `#[cfg(test)]`.

use std::path::{Path, PathBuf};

/// Names that only serve to write, start a kernel or reach a test door.
const FORBIDDEN: &[&str] = &[
    "ItemWriter",
    "ItemStore::open",
    "open_for_tests",
    "KernelKey",
    "disc::append",
    "disc::persist",
    "append_in_place",
    "persist_new",
    "append_batch",
    "Tron::boot",
    "Tron::open",
    "mws_journal",
    "mws_holds",
    "mws_domain",
    "forget_memory",
    "key_known_after_restart",
];

/// (file, name) pairs that are allowed: the two places a kernel starts.
const BOOT_SITES: &[(&str, &str)] = &[
    ("crates/flynnosd/src/daemon.rs", "Tron::boot"),
    ("crates/flynnos-mcp/src/bin/flynnos-mcp.rs", "Tron::boot"),
];

fn crate_of(rel: &str) -> Option<&str> {
    let mut parts = rel.split('/');
    (parts.next() == Some("crates") || rel.starts_with("tools/"))
        .then(|| parts.next())
        .flatten()
}

fn may_write(rel: &str) -> bool {
    let c = crate_of(rel).unwrap_or("");
    (rel.starts_with("crates/")
        && (c == "flynnos-items"
            || c == "flynnos-tron"
            || c == "flynnos-junk"
            || c.starts_with("disc")))
        || rel == "crates/flynnosd/src/archive.rs"
}

/// A test directory of a crate (`crates/x/tests/...`), not a path that merely
/// contains the word.
fn is_test_dir(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    parts.len() > 3 && ["tests", "benches", "examples", "kani"].contains(&parts[2])
}

/// The code of a Rust file without comments and with every string and char
/// literal emptied, so names only count where they are code.
fn code_only(src: &str) -> String {
    let b: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let next = b.get(i + 1).copied();
        if c == '/' && next == Some('/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            let mut depth = 0;
            while i < b.len() {
                if b[i] == '/' && b.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if b[i] == '*' && b.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            out.push(' ');
        } else if c == 'r'
            && (next == Some('"') || next == Some('#'))
            && !b
                .get(i.wrapping_sub(1))
                .is_some_and(|p| p.is_alphanumeric() || *p == '_')
        {
            // raw string r"..." / r#"..."#
            let mut j = i + 1;
            let mut hashes = 0;
            while b.get(j) == Some(&'#') {
                hashes += 1;
                j += 1;
            }
            if b.get(j) != Some(&'"') {
                out.push(c);
                i += 1;
                continue;
            }
            j += 1;
            loop {
                if j >= b.len() {
                    break;
                }
                if b[j] == '"' && (0..hashes).all(|k| b.get(j + 1 + k) == Some(&'#')) {
                    j += 1 + hashes;
                    break;
                }
                j += 1;
            }
            out.push_str("\"\"");
            i = j;
        } else if c == '"' {
            i += 1;
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            out.push_str("\"\"");
        } else if c == '\'' && b.get(i + 2) == Some(&'\'') {
            out.push_str("' '");
            i += 3;
        } else if c == '\'' && next == Some('\\') {
            let mut j = i + 2;
            while j < b.len() && b[j] != '\'' {
                j += 1;
            }
            out.push_str("' '");
            i = j + 1;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// `code` without the items marked `#[cfg(test)]` (a module, fn or use).
fn without_test_items(code: &str) -> String {
    let mut out = String::new();
    let mut rest = code;
    while let Some(at) = rest.find("#[cfg(test)]") {
        out.push_str(&rest[..at]);
        let after = &rest[at + "#[cfg(test)]".len()..];
        let brace = after.find('{');
        let semi = after.find(';');
        let end = match (brace, semi) {
            (Some(b), Some(s)) if s < b => s + 1,
            (Some(b), _) => {
                let mut depth = 0usize;
                let mut end = after.len();
                for (k, ch) in after[b..].char_indices() {
                    match ch {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                end = b + k + 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                end
            }
            (None, Some(s)) => s + 1,
            (None, None) => after.len(),
        };
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// Whitespace removed around `::` and runs of whitespace made one space, so
/// `ItemStore ::\n open` reads as `ItemStore::open`.
fn squeeze(code: &str) -> String {
    let one = code.split_whitespace().collect::<Vec<_>>().join(" ");
    one.replace(" ::", "::").replace(":: ", "::")
}

fn word_at(hay: &str, needle: &str) -> bool {
    let mut from = 0;
    while let Some(k) = hay[from..].find(needle) {
        let s = from + k;
        let e = s + needle.len();
        let before = hay[..s].chars().next_back();
        let after = hay[e..].chars().next();
        let id = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        if !id(before) && !id(after) {
            return true;
        }
        from = e;
    }
    false
}

/// The write paths one source file names (`rel` from the workspace root).
fn scan(rel: &str, src: &str) -> Vec<String> {
    if may_write(rel) || is_test_dir(rel) {
        return Vec::new();
    }
    let code = squeeze(&without_test_items(&code_only(src)));
    let mut out = Vec::new();
    for f in FORBIDDEN {
        if word_at(&code, f) && !BOOT_SITES.contains(&(rel, f)) {
            out.push(format!("{rel}: names {f}"));
        }
    }
    // `use disc::{.., append, ..}`, `use disc::*`, nested groups included
    let mut from = 0;
    while let Some(k) = code[from..].find("use disc::") {
        let s = from + k;
        let e = code[s..].find(';').map_or(code.len(), |x| s + x);
        let stmt = &code[s..e];
        let names: Vec<&str> = stmt
            .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '*')
            .collect();
        if names.iter().any(|t| ["append", "persist", "*"].contains(t)) || stmt.contains('*') {
            out.push(format!("{rel}: imports a ledger append ({stmt})"));
        }
        from = e.max(s + 1);
    }
    out
}

/// A manifest that enables a test-only feature outside `[dev-dependencies]`.
fn scan_manifest(rel: &str, toml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut section = String::new();
    for (n, line) in toml.lines().enumerate() {
        let l = line.split('#').next().unwrap_or("").trim();
        if l.starts_with('[') {
            section = l.to_owned();
            continue;
        }
        let uses = l.contains("\"test-writer\"") || l.contains("\"conformance\"");
        if uses && section != "[dev-dependencies]" {
            out.push(format!("{rel}:{}: {l} (in {section})", n + 1));
        }
    }
    out
}

fn files(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            files(&p, ext, out);
        } else if p
            .file_name()
            .is_some_and(|n| n.to_string_lossy().ends_with(ext))
        {
            out.push(p);
        }
    }
}

fn rel(root: &Path, f: &Path) -> String {
    f.strip_prefix(root)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/")
}

#[test]
fn nothing_outside_the_kernel_can_write() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut rs = Vec::new();
    let mut toml = Vec::new();
    for top in ["crates", "tools"] {
        files(&root.join(top), ".rs", &mut rs);
        files(&root.join(top), "Cargo.toml", &mut toml);
    }
    assert!(rs.len() > 50, "the scan found the sources");
    let mut bad = Vec::new();
    for f in &rs {
        bad.extend(scan(&rel(&root, f), &std::fs::read_to_string(f).unwrap()));
    }
    for f in &toml {
        bad.extend(scan_manifest(
            &rel(&root, f),
            &std::fs::read_to_string(f).unwrap(),
        ));
    }
    assert!(
        bad.is_empty(),
        "only flynnos-tron may write; these can:\n{}",
        bad.join("\n")
    );
}

#[test]
fn a_write_added_to_the_mcp_server_is_caught() {
    let mcp = "crates/flynnos-mcp/src/writes.rs";
    let caught = |src: &str| !scan(mcp, src).is_empty();
    assert!(caught("let (r, w) = ItemStore::open(k, s, schema, c, g)?;"));
    assert!(caught(
        "let (r, w) = ItemStore\n    ::open(k, s, schema, c, g)?;"
    ));
    assert!(caught(
        "fn sneak(w: &flynnos_items::store::ItemWriter<S>) {}"
    ));
    assert!(caught("use disc::{Ctx,\n    Draft, append};"));
    assert!(caught("use disc::{state::{State}, persist};"));
    assert!(caught("use disc::*;"));
    assert!(caught("fs.append_batch(&recs)?;"));
    assert!(caught("let j = self.tron.mws_journal();"));
    assert!(caught("let t = Tron::boot(store, p, c, k, r)?;"));
    assert!(caught(
        "#[cfg(test)]\nmod t {}\nfn f() { let _ = ItemStore::open; }"
    ));
    // comments and strings are not code
    assert!(!caught(
        "// ItemStore::open is the kernel's\nlet m = \"ItemWriter\";"
    ));
    assert!(!caught("/* append_batch */ let r = r#\"Tron::boot\"#;"));
    // test items, test directories and the kernel itself are fine
    assert!(!caught("#[cfg(test)]\nmod tests { use disc::{append}; }"));
    assert!(scan("crates/flynnos-mcp/tests/tools.rs", "ItemWriter").is_empty());
    assert!(!scan("crates/flynnos-mcp/src/tests/x.rs", "ItemWriter").is_empty());
    assert!(scan("crates/flynnos-tron/src/lib.rs", "ItemWriter").is_empty());
    // the boot sites may start a kernel and nothing more
    let d = "crates/flynnosd/src/daemon.rs";
    assert!(scan(d, "Tron::boot(s, p, c, k, r)").is_empty());
    assert!(!scan(d, "Tron::open(r, w, p, c, g)").is_empty());
    // a test-only feature in a normal dependency is caught
    let m = "[dependencies]\nflynnos-tron = { path = \"../flynnos-tron\", features = [\"conformance\"] }\n";
    assert_eq!(scan_manifest("crates/x/Cargo.toml", m).len(), 1);
    let m = "[dev-dependencies]\nflynnos-items = { path = \"../flynnos-items\", features = [\"test-writer\"] }\n";
    assert!(scan_manifest("crates/x/Cargo.toml", m).is_empty());
}
