//! `Principal::mcp_form` builds the one role (`agent_form`) that rule RC-015
//! lets write the form label, so it must stay the MCP confirm handler's alone.
//! It has to be `pub` (another crate calls it), so this test fails when any
//! production source other than its definition and that handler's apply path
//! calls it. Tests may call it.

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == "target" || n == ".git") {
                continue;
            }
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn only_the_confirm_handler_builds_the_form_principal() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    rust_files(&crates, &mut files);
    assert!(files.len() > 100, "the walk found {} files", files.len());
    let allowed = [
        Path::new("flynnos-tron").join("src").join("principal.rs"),
        Path::new("flynnos-mcp").join("src").join("writes.rs"),
    ];
    let mut stray = Vec::new();
    for f in &files {
        let rel = f.strip_prefix(&crates).unwrap_or(f);
        let in_tests = rel.components().any(|c| c.as_os_str() == "tests");
        if in_tests || allowed.iter().any(|a| rel.ends_with(a)) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        for (i, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            if code.contains("mcp_form(") {
                stray.push(format!("{}:{}", rel.display(), i + 1));
            }
        }
    }
    assert!(
        stray.is_empty(),
        "Principal::mcp_form is the confirm handler's alone; also called at {stray:?}"
    );
}
