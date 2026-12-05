//! One writer: the source check that keeps TRON the only writer (kernel
//! spec §2.1).
//!
//! The guarantee is this scan plus the data-dir lock (one kernel per
//! ledger). The types are defense in depth only: `ItemStore::open` accepts
//! only a key named `flynnos_tron::KernelKey` and pins the first key type it
//! accepts, but a type name can be copied by any crate whose library is also
//! called `flynnos_tron`, and a build script or `include!` can bring in code
//! no reviewer reads. So outside the allowed crates this scan also refuses
//! any `build.rs`, any `include!` or `OUT_DIR`, and any library, package or
//! binary named `flynnos_tron`. The test-only doors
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
    strip(src, false)
}

/// The code of a Rust file without comments but with its string literals, so
/// `env!("OUT_DIR")` is still seen.
fn code_and_strings(src: &str) -> String {
    strip(src, true)
}

/// Comments removed; string and char literals emptied unless `keep_strings`.
fn strip(src: &str, keep_strings: bool) -> String {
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
            if keep_strings {
                out.extend(&b[i..j.min(b.len())]);
            } else {
                out.push_str("\"\"");
            }
            i = j;
        } else if c == '"' {
            let start = i;
            i += 1;
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            if keep_strings {
                out.extend(&b[start..i.min(b.len())]);
            } else {
                out.push_str("\"\"");
            }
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

/// `name` with `-` read as `_`, as Cargo reads crate and binary names.
fn is_tron_name(name: &str) -> bool {
    name.replace('-', "_") == "flynnos_tron"
}

/// A path outside the kernel that could bring in unread code or pass for the
/// kernel: a build script, or a binary named `flynnos_tron`.
fn scan_path(rel: &str) -> Vec<String> {
    let mut out = Vec::new();
    let parts: Vec<&str> = rel.split('/').collect();
    if parts.last() == Some(&"build.rs") {
        out.push(format!("{rel}: a build script"));
    }
    if let Some(b) = parts.windows(2).position(|w| w == ["src", "bin"]) {
        let below = &parts[b + 2..];
        let stem = match below {
            [file] => file.strip_suffix(".rs"),
            [dir, "main.rs"] => Some(*dir),
            _ => None,
        };
        if stem.is_some_and(is_tron_name) {
            out.push(format!("{rel}: a binary named flynnos_tron"));
        }
    }
    out
}

/// `word` used as a macro (`include!`, `include !`), not `include_str!`.
fn macro_at(hay: &str, word: &str) -> bool {
    let mut from = 0;
    while let Some(k) = hay[from..].find(word) {
        let s = from + k;
        let e = s + word.len();
        let id = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        if !id(hay[..s].chars().next_back()) && hay[e..].trim_start().starts_with('!') {
            return true;
        }
        from = e;
    }
    false
}

/// The write paths one source file names (`rel` from the workspace root).
fn scan(rel: &str, src: &str) -> Vec<String> {
    if may_write(rel) {
        return Vec::new();
    }
    let mut out = scan_path(rel);
    if is_test_dir(rel) {
        return out;
    }
    let strings = code_and_strings(src);
    if macro_at(&strings, "include") {
        out.push(format!("{rel}: uses include!"));
    }
    if word_at(&strings, "OUT_DIR") {
        out.push(format!("{rel}: uses OUT_DIR"));
    }
    let code = squeeze(&without_test_items(&code_only(src)));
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

/// The string values of every `key = "..."` in a TOML line, inline tables
/// included (`bin = [{ name = "x" }]`).
fn values_of<'a>(l: &'a str, key: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(k) = l[from..].find(key) {
        let s = from + k;
        let e = s + key.len();
        from = e;
        let id = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-');
        if id(l[..s].chars().next_back()) || id(l[e..].chars().next()) {
            continue;
        }
        let Some(v) = l[e..].trim_start().strip_prefix('=') else {
            continue;
        };
        let v = v.trim_start();
        if let Some(v) = v.strip_prefix('"').or_else(|| v.strip_prefix('\'')) {
            let end = v.find(['"', '\'']).unwrap_or(v.len());
            out.push(&v[..end]);
        } else {
            out.push(v.split([',', '}', ' ']).next().unwrap_or(""));
        }
    }
    out
}

/// A manifest that enables a test-only feature outside `[dev-dependencies]`,
/// or, outside the crates allowed to write, one that names a library,
/// package or binary `flynnos_tron`, declares a build script or is a
/// procedural macro (each brings in code the source scan cannot read, or
/// passes for the kernel).
fn scan_manifest(rel: &str, toml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut section = String::new();
    let outside = !may_write(rel);
    for (n, line) in toml.lines().enumerate() {
        let l = line.split('#').next().unwrap_or("").trim();
        if l.starts_with('[') {
            section = l.to_owned();
            continue;
        }
        let at = || format!("{rel}:{}: {l} (in {section})", n + 1);
        let uses = l.contains("\"test-writer\"") || l.contains("\"conformance\"");
        if uses && section != "[dev-dependencies]" {
            out.push(at());
        }
        if !outside || section.contains("dependencies") {
            continue;
        }
        if values_of(l, "name").into_iter().any(is_tron_name) {
            out.push(format!("{}: names a crate or binary flynnos_tron", at()));
        }
        if values_of(l, "build").into_iter().any(|v| v != "false") {
            out.push(format!("{}: declares a build script", at()));
        }
        if values_of(l, "proc-macro").contains(&"true") {
            out.push(format!("{}: a procedural macro", at()));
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

#[test]
fn a_build_script_outside_the_kernel_is_caught() {
    let x = "crates/flynnos-mcp/build.rs";
    assert!(!scan(x, "fn main() {}").is_empty());
    assert!(!scan("tools/privacy-hash/build.rs", "fn main() {}").is_empty());
    assert!(scan("crates/flynnos-tron/build.rs", "fn main() {}").is_empty());
    // a build script named in the manifest
    let m = "[package]\nname = \"x\"\nbuild = \"gen.rs\"\n";
    assert_eq!(scan_manifest("crates/x/Cargo.toml", m).len(), 1);
    let m = "[package]\nname = \"x\"\nbuild = false\n";
    assert!(scan_manifest("crates/x/Cargo.toml", m).is_empty());
    // and a procedural macro
    let m = "[lib]\nproc-macro = true\n";
    assert_eq!(scan_manifest("crates/x/Cargo.toml", m).len(), 1);
}

#[test]
fn include_and_out_dir_outside_the_kernel_are_caught() {
    let x = "crates/flynnos-mcp/src/gen.rs";
    let caught = |src: &str| !scan(x, src).is_empty();
    assert!(caught("include!(\"sneak.rs\");"));
    assert!(caught("std::include ! (\"sneak.rs\");"));
    assert!(caught("include!(concat!(env!(\"OUT_DIR\"), \"/w.rs\"));"));
    assert!(caught("const D: &str = env!(\"OUT_DIR\");"));
    assert!(caught("let d = option_env!(\"OUT_DIR\");"));
    // other macros, comments and the kernel itself are fine
    assert!(!caught("let b = include_str!(\"README.md\");"));
    assert!(!caught("// include!(\"x.rs\") and OUT_DIR"));
    assert!(scan("crates/flynnos-tron/src/x.rs", "include!(\"x.rs\");").is_empty());
}

#[test]
fn a_crate_or_binary_named_flynnos_tron_is_caught() {
    let caught = |m: &str| !scan_manifest("crates/x/Cargo.toml", m).is_empty();
    assert!(caught("[lib]\nname = \"flynnos_tron\"\n"));
    assert!(caught(
        "[[bin]]\nname = \"flynnos-tron\"\npath = \"src/x.rs\"\n"
    ));
    assert!(caught("[package]\nname = \"flynnos-tron\"\n"));
    assert!(caught(
        "bin = [{ name = \"flynnos_tron\", path = \"a.rs\" }]\n"
    ));
    // depending on the kernel, or another name, is fine
    assert!(!caught(
        "[dependencies]\nflynnos-tron = { path = \"../flynnos-tron\" }\n"
    ));
    assert!(!caught("[[bin]]\nname = \"flynnos-mcp\"\n"));
    assert!(!caught("[lib]\nname = \"flynnos_tron_ext\"\n"));
    // the kernel's own manifest names itself
    let own = "[package]\nname = \"flynnos-tron\"\n";
    assert!(scan_manifest("crates/flynnos-tron/Cargo.toml", own).is_empty());
}

#[test]
fn a_binary_file_named_flynnos_tron_is_caught() {
    for f in [
        "crates/flynnos-mcp/src/bin/flynnos_tron.rs",
        "crates/flynnos-mcp/src/bin/flynnos-tron.rs",
        "crates/flynnos-mcp/src/bin/flynnos_tron/main.rs",
        "tools/privacy-hash/src/bin/flynnos_tron.rs",
    ] {
        assert!(!scan(f, "fn main() {}").is_empty(), "{f}");
    }
    assert!(scan("crates/flynnos-mcp/src/bin/flynnos-mcp.rs", "fn main() {}").is_empty());
    assert!(scan("crates/flynnos-mcp/src/bin/other/flynnos_tron.rs", "").is_empty());
}
