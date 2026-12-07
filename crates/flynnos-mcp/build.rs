//! Embeds the GEM pages (`docs/gem/<kind>/<slug>.md`) in the binary, so the
//! pages ARCADE serves are always the ones written for that exact code
//! (`get @gem`, `get @gem/<kind>/<slug>`). Nothing is read from disk at run
//! time. A build outside the repository has no pages and serves none.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets it"));
    let root = manifest.join("../../docs/gem");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut pages: Vec<(String, String, PathBuf)> = Vec::new();
    if let Ok(kinds) = std::fs::read_dir(&root) {
        for k in kinds.filter_map(Result::ok) {
            let kp = k.path();
            if !kp.is_dir() {
                continue;
            }
            let kind = k.file_name().to_string_lossy().into_owned();
            println!("cargo:rerun-if-changed={}", kp.display());
            let Ok(files) = std::fs::read_dir(&kp) else {
                continue;
            };
            for f in files.filter_map(Result::ok) {
                let p = f.path();
                let name = f.file_name().to_string_lossy().into_owned();
                if let Some(slug) = name.strip_suffix(".md") {
                    pages.push((kind.clone(), slug.to_string(), p));
                }
            }
        }
    }
    pages.sort();
    let mut out = String::from("pub static PAGES: &[(&str, &str, &str)] = &[\n");
    for (kind, slug, path) in &pages {
        let abs = Path::new(path)
            .canonicalize()
            .unwrap_or_else(|_| path.clone());
        writeln!(
            out,
            "    ({kind:?}, {slug:?}, include_str!({:?})),",
            abs.to_string_lossy()
        )
        .expect("write to a String");
    }
    out.push_str("];\n");
    let dest = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets it")).join("gem_pages.rs");
    std::fs::write(dest, out).expect("write gem_pages.rs");
}
