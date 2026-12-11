//! Builds the "Show me" refusal list from the Portal's screen files.
//!
//! Every Portal screen is one file, `web/src/screens/<id>.json`, and says in it
//! whether a show may open it. The screens that are refused on purpose (and
//! why) are collected here into `$OUT_DIR/show_refused.rs`, which `show.rs`
//! includes, so a new screen never edits a shared list on this side. A screen
//! with no policy, or a refusal with no reason, stops the build.

use std::{env, fs, path::Path};

fn main() {
    let dir = Path::new(&env::var("CARGO_MANIFEST_DIR").expect("cargo sets it"))
        .join("../../web/src/screens");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut rows: Vec<(u64, String, String)> = Vec::new();
    let entries = fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("a directory entry").path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        println!("cargo:rerun-if-changed={}", path.display());
        let text = fs::read_to_string(&path).expect("a readable screen file");
        let v: serde_json::Value = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("{}: not JSON: {e}", path.display()));
        let field = |k: &str| v.get(k).and_then(serde_json::Value::as_str);
        let (Some(screen), Some(route)) = (field("id"), field("path")) else {
            panic!("{}: needs an id and a path", path.display());
        };
        match field("show") {
            Some("allowed" | "own-rule") => {}
            Some("refused") => {
                let why = field("why").filter(|w| !w.is_empty());
                let why = why.unwrap_or_else(|| panic!("{screen}: a refusal needs a why"));
                let order = v["order"].as_u64().expect("an order number");
                rows.push((order, route.to_string(), why.to_string()));
            }
            other => panic!("{screen}: show must be allowed, refused or own-rule, not {other:?}"),
        }
    }
    rows.sort();
    let mut out = String::from("&[\n");
    for (_, route, why) in rows {
        out.push_str(&format!("    ({route:?}, {why:?}),\n"));
    }
    out.push_str("]\n");
    let dest = Path::new(&env::var("OUT_DIR").expect("cargo sets it")).join("show_refused.rs");
    fs::write(dest, out).expect("OUT_DIR is writable");
}
