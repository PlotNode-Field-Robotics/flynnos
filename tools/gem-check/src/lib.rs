//! GEM CHECK. See `docs/gem/README.md` for the page format and the rules.

pub mod combine;
pub mod pages;
pub mod surface;

use flynnos_ui_core::gem::groups;
use pages::{Page, TODO_MARK};
use std::collections::BTreeMap;
use std::path::Path;
use surface::Item;

/// The page folder, relative to the repo root.
pub const DIR: &str = "docs/gem";

/// What the base branch holds.
#[derive(Debug, Default, Clone)]
pub struct Base {
    /// page path -> page text
    pub pages: BTreeMap<String, String>,
    /// `docs/gem/README.md` exists on the base: GEM is set up there, so a
    /// base with no pages is an error (a failed read), not a first run.
    pub initialized: bool,
}

/// A failure, ready to print.
#[derive(Debug, PartialEq, Eq)]
pub struct Problem {
    pub key: String,
    pub text: String,
}

fn read(root: &Path, rel: &str) -> Option<String> {
    std::fs::read_to_string(root.join(rel)).ok()
}

/// The checks every item gets: the page exists, parses, names this item and
/// carries the current hash. Returns the page when it parsed.
fn load(root: &Path, it: &Item, out: &mut Vec<Problem>) -> Option<Page> {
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
        return None;
    };
    let page = match Page::parse(&text) {
        Ok(p) => p,
        Err(e) => {
            bad(format!("{path}: {e}"));
            return None;
        }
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
    if it.kind == "ui-action" {
        match page.group.as_deref() {
            Some(g) if groups::group(g).is_some() => {}
            Some(g) => bad(format!(
                "{path}: `group: {g}` is not one of {}",
                group_list()
            )),
            None => bad(format!(
                "{path}: add a `group:` line to the front matter, one of {}",
                group_list()
            )),
        }
    }
    Some(page)
}

fn group_list() -> String {
    groups::GROUPS
        .iter()
        .map(|g| g.id)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The result of the pull-request check.
#[derive(Debug, Default)]
pub struct Report {
    pub problems: Vec<Problem>,
    /// accepted exceptions, printed so a reviewer sees them
    pub notes: Vec<String>,
    /// things added or changed since the base
    pub touched: usize,
}

/// The pull-request check. Every item: page exists, parses, names the item,
/// current hash (cheap). Items added or changed against `base` also: the page
/// text differs from the base page's (or carries a new `text_unchanged`
/// reason) and no stub is left.
pub fn check_pr(root: &Path, items: &[Item], base: &Base) -> Report {
    let mut r = Report::default();
    let bootstrap = !base.initialized;
    if base.initialized && base.pages.is_empty() {
        r.problems.push(Problem {
            key: "base".into(),
            text: "the base has docs/gem/README.md but no pages: reading it failed, so nothing can be compared".into(),
        });
        return r;
    }
    let mut parsed = BTreeMap::new();
    for (path, text) in &base.pages {
        match Page::parse(text) {
            Ok(p) => {
                parsed.insert(path.clone(), p);
            }
            Err(e) => r.problems.push(Problem {
                key: path.clone(),
                text: format!("the page on the base branch does not parse: {e}"),
            }),
        }
    }
    for it in items {
        let page = load(root, it, &mut r.problems);
        if bootstrap {
            r.touched += 1;
            continue;
        }
        let bp = parsed.get(&it.path());
        let changed = bp.is_some_and(|b| b.spec_hash != it.spec_hash());
        if bp.is_some() && !changed {
            continue;
        }
        r.touched += 1;
        let Some(page) = page else { continue };
        let (key, path) = (it.key(), it.path());
        if let Some(b) = bp
            && b.body == page.body
        {
            match &page.text_unchanged {
                Some(reason) if b.text_unchanged.as_ref() != Some(reason) => {
                    r.notes.push(format!("{key}: page text left unchanged on purpose: {reason}"));
                }
                _ => r.problems.push(Problem {
                    key: key.clone(),
                    text: format!(
                        "{path}: {key} changed but the page text did not. Update the text, then stamp it (or, if the change needs no doc change, `--stamp {key} --text-unchanged \"why\"`)"
                    ),
                }),
            }
        }
        if page.body.contains(TODO_MARK) {
            r.problems.push(Problem {
                key,
                text: format!(
                    "{path}: still a stub ({TODO_MARK}). New or changed things ship with a written page"
                ),
            });
        }
    }
    r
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
        load(root, it, &mut p);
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
                    s += &format!("- `{}`: {}\n", p.key, p.text);
                }
                s += "\n";
            }
        }
        // a zero-width space after each @ keeps ids like @system from mentioning anyone
        s.replace('@', "@\u{200B}")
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
/// a stub, and a page whose text equals `base`'s unless `text_unchanged` gives
/// a reason (written into the page as `text_unchanged: <reason>`, honoured by
/// `pr` once): stamping is for after the text was updated.
pub fn stamp(
    root: &Path,
    it: &Item,
    base: Option<&str>,
    text_unchanged: Option<&str>,
) -> Result<String, String> {
    let rel = it.path();
    let text = read(root, &rel).ok_or_else(|| format!("no page at {rel}; run `seed` first"))?;
    let page = Page::parse(&text).map_err(|e| format!("{rel}: {e}"))?;
    if page.body.contains(TODO_MARK) {
        return Err(format!("{rel} is still a stub: write the page first"));
    }
    let reason = text_unchanged.map(str::trim);
    if let Some(r) = reason
        && (r.is_empty() || r.contains('\n'))
    {
        return Err("--text-unchanged needs a one-line reason".into());
    }
    let same = base
        .and_then(|b| Page::parse(b).ok())
        .is_some_and(|b| b.body == page.body);
    if same && reason.is_none() {
        return Err(format!(
            "{rel}: the text equals the base branch's. Update it for the change, or pass --text-unchanged \"reason\" if the change needs no doc change"
        ));
    }
    let reason = if same { reason } else { None };
    std::fs::write(root.join(&rel), page.stamped(&it.spec_hash(), reason))
        .map_err(|e| e.to_string())?;
    Ok(rel)
}

/// Stamps every page of `kind` whose `spec_hash` is stale, one `stamp` each,
/// with the same refusals (stub, text equal to the base's without a reason).
/// A change that touches the spec of every thing of one kind (a new optional
/// property on all tools) then needs one command with one reason, not one per
/// page. Pages already current are left alone. `base_text` gives the base
/// branch's page text for a path. Stops at the first refusal and names it;
/// pages stamped before it stay stamped.
pub fn stamp_stale(
    root: &Path,
    items: &[Item],
    kind: &str,
    base_text: &dyn Fn(&str) -> Option<String>,
    text_unchanged: Option<&str>,
) -> Result<Vec<String>, String> {
    if !items.iter().any(|i| i.kind == kind) {
        return Err(format!("no registered things of kind {kind}"));
    }
    let mut done = Vec::new();
    for it in items.iter().filter(|i| i.kind == kind) {
        let rel = it.path();
        let current = read(root, &rel)
            .and_then(|t| Page::parse(&t).ok())
            .is_some_and(|p| p.spec_hash == it.spec_hash());
        if current {
            continue;
        }
        let b = base_text(&rel);
        done.push(stamp(root, it, b.as_deref(), text_unchanged)?);
    }
    Ok(done)
}

/// The pages on `base` (a git ref), read with one `git cat-file --batch`.
pub fn read_base(root: &Path, base: &str) -> Result<Base, String> {
    let readme = format!("{DIR}/README.md");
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
    let listing = String::from_utf8_lossy(&ls.stdout).into_owned();
    let mut out = Base {
        initialized: listing.lines().any(|l| l == readme),
        ..Base::default()
    };
    let paths: Vec<String> = listing
        .lines()
        // `screens/` holds the generated combined pages (F-042), checked by
        // `combine::check`, not pages of things: skip it here as `pages::list` does.
        .filter(|l| {
            l.ends_with(".md")
                && !l.ends_with("README.md")
                && !l.starts_with(&format!("{DIR}/screens/"))
        })
        .map(str::to_owned)
        .collect();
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
        out.pages
            .insert(p.clone(), String::from_utf8_lossy(&buf).into_owned());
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
