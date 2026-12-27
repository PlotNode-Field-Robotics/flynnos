//! One writer: the source check that keeps TRON the only writer (kernel
//! spec §2.1).
//!
//! The guarantee is this scan plus the data-dir lock (one kernel per
//! ledger). The types are defense in depth only: `ItemStore::open` accepts
//! only a key named `flynnos_tron::KernelKey` and pins the first key type it
//! accepts, but a type name can be copied by any crate whose library is also
//! called `flynnos_tron`, and a build script, `include` or `#[path]` can
//! bring in code no reviewer reads. So outside the allowed crates this scan
//! also refuses any `build.rs` or build script, procedural macro, `include`,
//! `#[path]` attribute or `OUT_DIR`, any package or target named
//! `flynnos_tron`, and any target `path` that is not a scanned `.rs` file;
//! anywhere, a `.cargo/config*` with an `[env]` table. The test-only doors
//! (`ItemStore::open_for_tests`, the `conformance` accessors) sit behind
//! features that only dev-dependencies may enable. This test keeps it that
//! way: it fails if any crate outside the kernel names a way to write, or if
//! a manifest turns a test-only feature on for a normal build.
//!
//! **This guards against accidents, not a determined attacker.** It is a
//! text scan, not a compiler: a contributor who sets out to hide a write can
//! still find a way past it. Review is what catches that; this catches the
//! honest mistake of reaching for the writer from the wrong crate.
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
    "ItemStore::open_loaded",
    "open_loaded_for_tests",
    "open_for_tests",
    "KernelKey",
    "disc::append",
    "disc::persist",
    "append_in_place",
    "persist_new",
    "append_batch",
    "Tron::boot",
    "Tron::boot_loaded",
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
    ("crates/flynnosd/src/daemon.rs", "Tron::boot_loaded"),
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

/// The one crate outside the kernel allowed a build script (FT-484, FT-546):
/// `flynnos-gem-pages` lists `docs/gem` into `OUT_DIR` and `include!`s it. The
/// allowance is these two files and that crate's manifest, by exact path: a
/// `build.rs` anywhere else (including in `flynnos-mcp`) is still refused. It
/// lifts only the build-script, `include` and `OUT_DIR` checks; every name
/// check still applies to these files, and the manifest must have no
/// dependencies.
const GEM_PAGES_BUILD: &str = "crates/flynnos-gem-pages/build.rs";
const GEM_PAGES_LIB: &str = "crates/flynnos-gem-pages/src/lib.rs";
const GEM_PAGES_MANIFEST: &str = "crates/flynnos-gem-pages/Cargo.toml";

fn gem_pages_exempt(rel: &str) -> bool {
    rel == GEM_PAGES_BUILD || rel == GEM_PAGES_LIB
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

/// Whether any attribute (`#[...]`, `#![...]`, `cfg_attr` included) sets
/// `path = ...`: a module loaded from a file the scan may not read.
fn path_attr(code: &str) -> bool {
    let b: Vec<char> = code.chars().collect();
    let mut i = 0;
    while i < b.len() {
        if b[i] != '#' {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < b.len() && (b[j].is_whitespace() || b[j] == '!') {
            j += 1;
        }
        if b.get(j) != Some(&'[') {
            i += 1;
            continue;
        }
        let mut depth = 0usize;
        let mut end = b.len();
        for (k, c) in b.iter().enumerate().skip(j) {
            match c {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        end = k;
                        break;
                    }
                }
                _ => {}
            }
        }
        let attr: String = b[j..end].iter().collect();
        let mut from = 0;
        while let Some(k) = attr[from..].find("path") {
            let s = from + k;
            let e = s + "path".len();
            let id = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
            if !id(attr[..s].chars().next_back()) && attr[e..].trim_start().starts_with('=') {
                return true;
            }
            from = e;
        }
        i = end.max(i + 1);
    }
    false
}

/// The write paths one source file names (`rel` from the workspace root).
fn scan(rel: &str, src: &str) -> Vec<String> {
    if may_write(rel) {
        return Vec::new();
    }
    let exempt = gem_pages_exempt(rel);
    let mut out = if exempt { Vec::new() } else { scan_path(rel) };
    if is_test_dir(rel) {
        return out;
    }
    if !exempt && word_at(&code_and_strings(src), "OUT_DIR") {
        out.push(format!("{rel}: uses OUT_DIR"));
    }
    let bare = code_only(src);
    // the bare word: `include!`, and `include` handed to a macro as an ident
    if !exempt && word_at(&bare, "include") {
        out.push(format!("{rel}: names include"));
    }
    if path_attr(&bare) {
        out.push(format!("{rel}: a #[path] attribute"));
    }
    let code = squeeze(&without_test_items(&bare));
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

/// A test-only feature turned on outside `dev-dependencies` (in a normal or
/// build dependency, a target table or the `[features]` table).
fn test_features(v: &toml::Value, at: &str, out: &mut Vec<String>) {
    match v {
        toml::Value::String(f) => {
            let f = f.rsplit('/').next().unwrap_or(f);
            if f == "test-writer" || f == "conformance" {
                out.push(format!("{at}: enables {f}"));
            }
        }
        toml::Value::Array(a) => a.iter().for_each(|x| test_features(x, at, out)),
        toml::Value::Table(t) => {
            for (k, x) in t {
                if k == "dev-dependencies" || k == "dev_dependencies" {
                    continue;
                }
                test_features(x, &format!("{at}.{k}"), out);
            }
        }
        _ => {}
    }
}

/// A target `path` the source scan reads: a relative `.rs` file that does not
/// leave the crate, and, for a library or binary, one under `src/`.
fn scanned_target_path(path: &str, in_src: bool) -> bool {
    let p = path.replace('\\', "/");
    p.ends_with(".rs")
        && !p.starts_with('/')
        && !p.contains(':')
        && !p.split('/').any(|c| c == "..")
        && (!in_src || p.starts_with("src/") || p.starts_with("./src/"))
}

/// A manifest, parsed as Cargo parses it. Anywhere: a test-only feature
/// outside `dev-dependencies`. Outside the crates allowed to write: a
/// package or target (lib, bin, example, test, bench) named `flynnos_tron`;
/// a build script; a procedural macro; a target `path` the scan does not
/// read. A manifest that does not parse is refused.
fn scan_manifest(rel: &str, text: &str) -> Vec<String> {
    let doc: toml::Table = match text.parse() {
        Ok(d) => d,
        Err(e) => return vec![format!("{rel}: not valid TOML ({e})")],
    };
    let mut out = Vec::new();
    for (k, v) in &doc {
        if k != "dev-dependencies" && k != "dev_dependencies" {
            test_features(v, &format!("{rel}: {k}"), &mut out);
        }
    }
    if may_write(rel) {
        return out;
    }
    let str_of =
        |t: &toml::Table, k: &str| t.get(k).and_then(toml::Value::as_str).map(str::to_owned);
    if let Some(pkg) = doc.get("package").and_then(toml::Value::as_table) {
        if str_of(pkg, "name").is_some_and(|n| is_tron_name(&n)) {
            out.push(format!("{rel}: a package named flynnos_tron"));
        }
        let gem_pages = rel == GEM_PAGES_MANIFEST;
        let build_ok = match pkg.get("build") {
            None => true,
            Some(b) if b.as_bool() == Some(false) => true,
            Some(b) => gem_pages && b.as_str() == Some("build.rs"),
        };
        if !build_ok {
            out.push(format!("{rel}: declares a build script"));
        }
        if gem_pages {
            // top level and under every `[target.<cfg>]`, both spellings
            const DEPS: &[&str] = &[
                "dependencies",
                "build-dependencies",
                "build_dependencies",
                "dev-dependencies",
                "dev_dependencies",
            ];
            let mut tables = vec![("".to_owned(), &doc)];
            if let Some(t) = doc.get("target").and_then(toml::Value::as_table) {
                for (cfg, v) in t {
                    if let Some(v) = v.as_table() {
                        tables.push((format!("target.{cfg}."), v));
                    }
                }
            }
            for (at, t) in tables {
                for k in DEPS {
                    if t.get(*k)
                        .and_then(toml::Value::as_table)
                        .is_some_and(|d| !d.is_empty())
                    {
                        out.push(format!("{rel}: the build-script crate has {at}{k}"));
                    }
                }
            }
        }
    }
    let mut targets: Vec<(&str, &toml::Table)> = Vec::new();
    if let Some(lib) = doc.get("lib").and_then(toml::Value::as_table) {
        targets.push(("lib", lib));
    }
    for kind in ["bin", "example", "test", "bench"] {
        if let Some(list) = doc.get(kind).and_then(toml::Value::as_array) {
            targets.extend(
                list.iter()
                    .filter_map(toml::Value::as_table)
                    .map(|t| (kind, t)),
            );
        }
    }
    for (kind, t) in targets {
        if str_of(t, "name").is_some_and(|n| is_tron_name(&n)) {
            out.push(format!("{rel}: a {kind} named flynnos_tron"));
        }
        for pm in ["proc-macro", "proc_macro"] {
            if t.get(pm).and_then(toml::Value::as_bool) == Some(true) {
                out.push(format!("{rel}: a procedural macro"));
            }
        }
        if let Some(p) = t.get("path") {
            let in_src = kind == "lib" || kind == "bin";
            if !p.as_str().is_some_and(|p| scanned_target_path(p, in_src)) {
                out.push(format!("{rel}: {kind} path {p} is not a scanned .rs file"));
            }
        }
    }
    out
}

/// A Cargo config that sets environment variables for every build.
fn scan_cargo_config(rel: &str, text: &str) -> Vec<String> {
    match text.parse::<toml::Table>() {
        Ok(d) if d.contains_key("env") => vec![format!("{rel}: an [env] table")],
        Ok(_) => Vec::new(),
        Err(e) => vec![format!("{rel}: not valid TOML ({e})")],
    }
}

/// Every `.cargo/config*` under `dir`.
fn cargo_configs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            if name != "target" && name != ".git" {
                cargo_configs(&p, out);
            }
        } else if name.starts_with("config")
            && p.parent()
                .and_then(Path::file_name)
                .is_some_and(|d| d == ".cargo")
        {
            out.push(p);
        }
    }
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
    toml.push(root.join("Cargo.toml"));
    for f in &toml {
        bad.extend(scan_manifest(
            &rel(&root, f),
            &std::fs::read_to_string(f).unwrap(),
        ));
    }
    let mut configs = Vec::new();
    cargo_configs(&root, &mut configs);
    for f in &configs {
        bad.extend(scan_cargo_config(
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
    assert!(caught("let t = Tron::boot_loaded(l, p, c, k, r)?;"));
    assert!(caught("let s = ItemStore::open_loaded(k, l, s, c, r)?;"));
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
fn the_gem_pages_allowance_is_that_one_crate() {
    let build = "fn main() { let d = std::env::var(\"OUT_DIR\"); }";
    let lib = "include!(concat!(env!(\"OUT_DIR\"), \"/gem_files.rs\"));";
    // allowed: the two files of that crate, by exact path
    assert!(scan("crates/flynnos-gem-pages/build.rs", build).is_empty());
    assert!(scan("crates/flynnos-gem-pages/src/lib.rs", lib).is_empty());
    // not allowed: the same text anywhere else, flynnos-mcp included
    for rel in [
        "crates/flynnos-mcp/build.rs",
        "crates/flynnos-mcp/src/lib.rs",
        "crates/flynnosd/build.rs",
        "crates/flynnos-gem-pages-x/build.rs",
        "crates/flynnos-gem-pages/src/other.rs",
        "crates/flynnos-gem-pages/src/bin/x.rs",
        "tools/xtask/build.rs",
        "tools/flynnos-gem-pages/build.rs",
    ] {
        assert!(!scan(rel, build).is_empty(), "{rel} build");
        assert!(!scan(rel, lib).is_empty(), "{rel} lib");
    }
    // inside the crate the name checks still apply
    assert!(
        !scan(
            "crates/flynnos-gem-pages/build.rs",
            "fn f() { Tron::boot(); }"
        )
        .is_empty()
    );
    // manifests: only that crate may declare `build = "build.rs"`, with no deps
    let m = "[package]\nname = \"x\"\nbuild = \"build.rs\"\n";
    assert!(scan_manifest(GEM_PAGES_MANIFEST, m).is_empty());
    assert_eq!(scan_manifest("crates/flynnos-mcp/Cargo.toml", m).len(), 1);
    assert_eq!(scan_manifest("crates/other/Cargo.toml", m).len(), 1);
    let other = "[package]\nname = \"x\"\nbuild = \"gen.rs\"\n";
    assert_eq!(scan_manifest(GEM_PAGES_MANIFEST, other).len(), 1);
    let deps = format!("{m}[dependencies]\nserde = \"1\"\n");
    assert_eq!(scan_manifest(GEM_PAGES_MANIFEST, &deps).len(), 1);
    // a dependency under a target table or the old underscore spelling too
    for extra in [
        "[target.'cfg(unix)'.dependencies]\nserde = \"1\"\n",
        "[target.'cfg(all())'.build-dependencies]\ncc = \"1\"\n",
        "[build_dependencies]\ncc = \"1\"\n",
        "[dev_dependencies]\nserde = \"1\"\n",
    ] {
        let t = format!("{m}{extra}");
        assert_eq!(scan_manifest(GEM_PAGES_MANIFEST, &t).len(), 1, "{extra}");
    }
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

#[test]
fn manifests_are_read_as_cargo_reads_them() {
    let caught = |m: &str| !scan_manifest("crates/x/Cargo.toml", m).is_empty();
    // the reviewer's repro: a quoted key and a target path to a non-Rust file
    assert!(caught(
        "[lib]\n\"name\" = \"flynnos_tron\"\npath = \"src/helper.txt\"\n"
    ));
    assert!(caught("[lib]\n\"name\" = \"flynnos_tron\"\n"));
    assert!(caught("[lib]\npath = \"src/helper.txt\"\n"));
    assert!(caught("[lib]\n'name' = '''flynnos-tron'''\n"));
    assert!(caught("[package]\n\"name\" = 'flynnos_tron'\n"));
    assert!(caught("lib = { name = \"flynnos_tron\" }\n"));
    for kind in ["bin", "example", "test", "bench"] {
        assert!(
            caught(&format!("[[{kind}]]\nname = \"flynnos-tron\"\n")),
            "{kind}"
        );
    }
    // target paths outside what the scan reads
    assert!(caught("[[bin]]\nname = \"b\"\npath = \"tests/b.rs\"\n"));
    assert!(caught(
        "[[bin]]\nname = \"b\"\npath = \"src/../../y/b.rs\"\n"
    ));
    assert!(caught("[[bin]]\nname = \"b\"\npath = \"/tmp/b.rs\"\n"));
    assert!(caught(
        "[[example]]\nname = \"e\"\npath = \"examples/e.txt\"\n"
    ));
    assert!(!caught("[[bin]]\nname = \"b\"\npath = \"src/bin/b.rs\"\n"));
    assert!(!caught("[[test]]\nname = \"t\"\npath = \"tests/t.rs\"\n"));
    // build scripts and proc macros in any spelling
    assert!(caught("[package]\nname = \"x\"\n\"build\" = 'gen.rs'\n"));
    assert!(caught("lib = { proc_macro = true }\n"));
    // a test-only feature in a target-specific or forwarded spot
    assert!(caught(
        "[target.'cfg(unix)'.dependencies]\nflynnos-tron = { path = \"../flynnos-tron\", features = ['conformance'] }\n"
    ));
    assert!(caught(
        "[features]\ndefault = [\"flynnos-tron/conformance\"]\n"
    ));
    assert!(!caught(
        "[target.'cfg(unix)'.dev-dependencies]\nflynnos-tron = { path = \"../flynnos-tron\", features = [\"conformance\"] }\n"
    ));
    // a manifest that does not parse is refused
    assert!(caught("[lib\nname = \"x\"\n"));
}

#[test]
fn a_bare_include_or_path_attribute_is_caught() {
    let x = "crates/flynnos-mcp/src/gen.rs";
    let caught = |src: &str| !scan(x, src).is_empty();
    // the reviewer's repro: include handed to a macro as an ident
    assert!(caught(
        "macro_rules! m { ($i:ident) => { $i!(\"helper.txt\"); } }\nm!(include);"
    ));
    assert!(caught("use std::include as inc;"));
    assert!(caught("#[path = \"helper.txt\"]\nmod helper;"));
    assert!(caught("#[ path\n = \"h.rs\" ] mod h;"));
    assert!(caught("#![path = \"h.rs\"]"));
    assert!(caught("#[cfg_attr(unix, path = \"h.rs\")]\nmod h;"));
    // other attributes and words that only contain the names are fine
    assert!(!caught("#[derive(Debug)]\nstruct S { path: String }"));
    assert!(!caught(
        "let path = p; let included = 1; let b = include_bytes!(\"x\");"
    ));
    assert!(!caught("#[doc = \"path = x\"]\nfn f() {}"));
    assert!(scan("crates/flynnos-tron/src/x.rs", "#[path = \"h.rs\"] mod h;").is_empty());
}

#[test]
fn a_cargo_config_with_env_is_caught() {
    let c = ".cargo/config.toml";
    assert_eq!(
        scan_cargo_config(c, "[env]\nOUT_DIR = \"/tmp/x\"\n").len(),
        1
    );
    assert_eq!(scan_cargo_config(c, "env = { X = \"1\" }\n").len(), 1);
    assert_eq!(scan_cargo_config(c, "[env\n").len(), 1);
    assert!(scan_cargo_config(c, "[build]\nrustflags = [\"-Dwarnings\"]\n").is_empty());
}
