//! GEM CHECK. See `docs/gem/README.md` for the page format and the rules.

pub mod pages;
pub mod surface;

use pages::{Page, TODO_MARK};
use std::collections::BTreeMap;
use std::path::Path;
use surface::Item;

/// The page folder, relative to the repo root.
pub const DIR: &str = "docs/gem";

/// What the base branch holds: page path -> page text.
pub type Base = BTreeMap<String, String>;

/// A failure, ready to print.
#[derive(Debug, PartialEq, Eq)]
pub struct Problem {
    pub key: String,
    pub text: String,
}

fn read(root: &Path, rel: &str) -> Option<String> {
    std::fs::read_to_string(root.join(rel)).ok()
}

/// The checks of one item against its page. `base` is the page on the base
/// branch (None for a new item), `todo` whether a stub page fails.
fn check_item(root: &Path, it: &Item, base: Option<&str>, todo: bool, out: &mut Vec<Problem>) {
    let path = it.path();
    let key = it.key();
    let mut bad = |text: String| {
        out.push(Problem {
            key: key.clone(),
            text,
        })
    };
    let Some(text) = read(root, &path) else {
        bad(format!(
            "no GEM page. Create {path} (`cargo run -p gem-check -- seed` writes a stub; then write it)"
        ));
        return;
    };
    let page = match Page::parse(&text) {
        Ok(p) => p,
        Err(e) => return bad(format!("{path}: {e}")),
    };
    if page.id != it.id || page.kind != it.kind {
        bad(format!(
            "{path}: front matter says {}/{}, expected {key}",
            page.kind, page.id
        ));
    }
    if page.spec_hash != it.spec_hash() {
        bad(format!(
            "update the GEM page for {key}: its spec changed (page has {}, code has {}). Edit {path}, then run `cargo run -p gem-check -- --stamp {key}`",
            page.spec_hash,
            it.spec_hash()
        ));
    }
    if let Some(b) = base.and_then(|b| Page::parse(b).ok())
        && b.spec_hash != it.spec_hash()
        && b.body == page.body
    {
        bad(format!(
            "{path}: {key} changed but the page text did not. Update the text, then stamp it"
        ));
    }
    if todo && page.body.contains(TODO_MARK) {
        bad(format!(
            "{path}: still a stub ({TODO_MARK}). New or changed things ship with a written page"
        ));
    }
}

/// The pull-request check: only items added or changed against `base`.
/// Returns the problems and how many items were looked at.
pub fn check_pr(root: &Path, items: &[Item], base: &Base) -> (Vec<Problem>, usize) {
    let mut out = Vec::new();
    // No pages on the base branch yet: the change that adds them. Nothing
    // is "changed", so only existence and hashes are checked.
    let bootstrap = base.is_empty();
    let mut touched = 0;
    for it in items {
        let b = base.get(&it.path()).map(String::as_str);
        let changed = match b.and_then(|t| Page::parse(t).ok()) {
            None => true,
            Some(p) => p.spec_hash != it.spec_hash(),
        };
        if bootstrap {
            check_item(root, it, None, false, &mut out);
            touched += 1;
        } else if changed {
            check_item(root, it, b, true, &mut out);
            touched += 1;
        }
    }
    (out, touched)
}

/// The audit's findings.
#[derive(Default)]
pub struct Audit {
    pub items: usize,
    pub missing: Vec<Problem>,
    pub stale: Vec<Problem>,
    pub orphans: Vec<Problem>,
    /// stub pages per page folder
    pub todo: BTreeMap<String, usize>,
}

/// Everything: missing, stale, orphans, and the stub count.
pub fn audit(root: &Path, items: &[Item]) -> Audit {
    let mut a = Audit {
        items: items.len(),
        ..Audit::default()
    };
    let mut known = std::collections::BTreeSet::new();
    for it in items {
        known.insert(it.path());
        let mut p = Vec::new();
        check_item(root, it, None, false, &mut p);
        for x in p {
            if x.text.starts_with("no GEM page") {
                a.missing.push(x);
            } else {
                a.stale.push(x);
            }
        }
        if read(root, &it.path()).is_some_and(|t| t.contains(TODO_MARK)) {
            *a.todo.entry(it.kind.to_string()).or_default() += 1;
        }
    }
    for rel in pages::list(root) {
        if !known.contains(&rel) {
            a.orphans.push(Problem {
                key: rel.clone(),
                text: format!("orphan page {rel}: nothing registered matches it any more. Delete it, or restore the thing"),
            });
        }
    }
    a
}

impl Audit {
    pub fn todo_total(&self) -> usize {
        self.todo.values().sum()
    }

    pub fn failed(&self) -> bool {
        !(self.missing.is_empty() && self.stale.is_empty() && self.orphans.is_empty())
    }

    /// The Markdown summary (job summary, nightly issue body).
    pub fn markdown(&self) -> String {
        let mut s = String::from("## GEM audit\n\n");
        s += &format!(
            "- registered things: {}\n- missing pages: {}\n- stale pages (spec_hash differs): {}\n- orphan pages: {}\n- stub pages (`{TODO_MARK}`): {}\n\n",
            self.items,
            self.missing.len(),
            self.stale.len(),
            self.orphans.len(),
            self.todo_total()
        );
        if !self.todo.is_empty() {
            s += "Stubs by folder:\n";
            for (k, n) in &self.todo {
                s += &format!("- {k}: {n}\n");
            }
            s += "\n";
        }
        for (title, list) in [
            ("Missing", &self.missing),
            ("Stale", &self.stale),
            ("Orphans", &self.orphans),
        ] {
            if !list.is_empty() {
                s += &format!("### {title}\n");
                for p in list {
                    s += &format!("- {}: {}\n", p.key, p.text);
                }
                s += "\n";
            }
        }
        s
    }
}

/// Writes a stub for every item with no page. Returns the paths written.
pub fn seed(root: &Path, items: &[Item]) -> std::io::Result<Vec<String>> {
    let mut written = Vec::new();
    for it in items {
        let rel = it.path();
        let full = root.join(&rel);
        if full.exists() {
            continue;
        }
        if let Some(dir) = full.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&full, pages::stub(it))?;
        written.push(rel);
    }
    Ok(written)
}

/// Rewrites a page's `spec_hash` to the code's. Refuses a page that is still
/// a stub, and (unless `allow_same_text`) a page whose text equals `base`'s:
/// stamping is for after the text was updated.
pub fn stamp(
    root: &Path,
    it: &Item,
    base: Option<&str>,
    allow_same_text: bool,
) -> Result<String, String> {
    let rel = it.path();
    let text = read(root, &rel).ok_or_else(|| format!("no page at {rel}; run `seed` first"))?;
    let page = Page::parse(&text).map_err(|e| format!("{rel}: {e}"))?;
    if page.body.contains(TODO_MARK) {
        return Err(format!("{rel} is still a stub: write the page first"));
    }
    if !allow_same_text
        && let Some(b) = base.and_then(|b| Page::parse(b).ok())
        && b.body == page.body
    {
        return Err(format!(
            "{rel}: the text equals the base branch's. Update it for the change, or pass --allow-same-text if the change needs no doc change (say why in the PR)"
        ));
    }
    std::fs::write(root.join(&rel), page.with_hash(&it.spec_hash())).map_err(|e| e.to_string())?;
    Ok(rel)
}

/// The pages on `base` (a git ref), read with one `git cat-file --batch`.
pub fn read_base(root: &Path, base: &str) -> Result<Base, String> {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::{Command, Stdio};
    let ls = Command::new("git")
        .current_dir(root)
        .args(["ls-tree", "-r", "--name-only", base, "--", DIR])
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !ls.status.success() {
        return Err(format!(
            "git ls-tree {base} failed: {}",
            String::from_utf8_lossy(&ls.stderr).trim()
        ));
    }
    let paths: Vec<String> = String::from_utf8_lossy(&ls.stdout)
        .lines()
        .filter(|l| l.ends_with(".md") && !l.ends_with("README.md"))
        .map(str::to_owned)
        .collect();
    let mut out = Base::new();
    if paths.is_empty() {
        return Ok(out);
    }
    let mut child = Command::new("git")
        .current_dir(root)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("git: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("git stdin")?;
    let want = paths.clone();
    let b = base.to_string();
    let writer = std::thread::spawn(move || {
        for p in want {
            if writeln!(stdin, "{b}:{p}").is_err() {
                break;
            }
        }
    });
    let mut r = BufReader::new(child.stdout.take().ok_or("git stdout")?);
    for p in &paths {
        let mut head = String::new();
        r.read_line(&mut head).map_err(|e| e.to_string())?;
        let size: usize = head
            .split_whitespace()
            .nth(2)
            .and_then(|n| n.parse().ok())
            .ok_or_else(|| format!("bad cat-file header {head:?}"))?;
        let mut buf = vec![0u8; size + 1];
        r.read_exact(&mut buf).map_err(|e| e.to_string())?;
        buf.truncate(size);
        out.insert(p.clone(), String::from_utf8_lossy(&buf).into_owned());
    }
    let _ = writer.join();
    let _ = child.wait();
    Ok(out)
}

/// A page's text on `base`, for `stamp`.
pub fn base_page(root: &Path, base: &str, rel: &str) -> Option<String> {
    let o = std::process::Command::new("git")
        .current_dir(root)
        .args(["show", &format!("{base}:{rel}")])
        .output()
        .ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}
