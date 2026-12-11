//! Lists `docs/gem` into `$OUT_DIR/gem_files.rs`: one `include_str!` per page
//! of `docs/gem/<kind>/<slug>.md`, sorted by kind then slug.
//!
//! This only reads `docs/gem` and writes one file under `OUT_DIR`. It does not
//! touch the network, the environment beyond Cargo's own variables, or any
//! other path. It replaces the committed `flynnos-mcp/src/gem_files.rs`, which
//! conflicted in almost every pull request.

use std::fmt::Write as _;
use std::path::Path;

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let gem = Path::new(&manifest)
        .join("../../docs/gem")
        .canonicalize()
        .expect("docs/gem exists");
    // The directory (a page added or removed) and every file in it (an edit).
    println!("cargo:rerun-if-changed={}", gem.display());
    let mut rows: Vec<(String, String)> = Vec::new();
    for kind in std::fs::read_dir(&gem).expect("read docs/gem") {
        let kind = kind.expect("entry");
        if !kind.file_type().expect("file type").is_dir() {
            continue;
        }
        println!("cargo:rerun-if-changed={}", kind.path().display());
        let kind_name = kind.file_name().to_string_lossy().into_owned();
        for f in std::fs::read_dir(kind.path()).expect("read kind dir") {
            let f = f.expect("entry");
            let name = f.file_name().to_string_lossy().into_owned();
            if let Some(slug) = name.strip_suffix(".md") {
                println!("cargo:rerun-if-changed={}", f.path().display());
                rows.push((kind_name.clone(), slug.to_string()));
            }
        }
    }
    rows.sort();
    let mut out = String::from("pub static PAGES: &[(&str, &str, &str)] = &[\n");
    for (k, s) in &rows {
        let path = gem.join(k).join(format!("{s}.md"));
        let _ = writeln!(
            out,
            "    ({k:?}, {s:?}, include_str!({:?})),",
            path.to_string_lossy()
        );
    }
    out.push_str("];\n");
    let dest = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("gem_files.rs");
    std::fs::write(dest, out).expect("write gem_files.rs");
}
