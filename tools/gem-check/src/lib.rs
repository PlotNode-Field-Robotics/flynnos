//! GEM CHECK. See `docs/gem/README.md` for the page format and the rules.

pub mod layout;
pub mod pages;
pub mod surface;

use flynnos_gem_pages::section;
use pages::{Page, TODO_MARK, Tree};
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
fn load<'a>(tree: &'a Tree, it: &Item, out: &mut Vec<Problem>) -> Option<&'a Page> {
    let path = it.path();
    let key = it.key();
    let mut bad = |text: String| {
        out.push(Problem {
            key: key.clone(),
            text,
        })
    };
    let home = layout::home(it).map(|(k, id)| Item::new(k, id, "", String::new()).path());
    let Some(found) = tree.found.get(&path) else {
        bad(match &home {
            // the bigger page is there: that is where this belongs
            Some(h) if tree.found.contains_key(h) => format!(
                "no GEM section. Add one to {h}: a heading, straight under it the line `{}`, then the text",
                section::marker(it.kind, &it.id, &it.spec_hash(), None)
            ),
            _ => format!(
                "no GEM page. Create {path} (`cargo run -p gem-check -- seed` writes a stub; then write it)"
            ),
        });
        return None;
    };
    if found.section && home.as_ref() != Some(&found.file) {
        bad(match &home {
            Some(h) => format!("{key} is a section of {h}, not of {}", found.file),
            None => format!(
                "{key} needs a page of its own, not a section in {}",
                found.file
            ),
        });
    }
    let path = &found.file;
    let page = match &found.page {
        Ok(p) => p,
        Err(e) => {
            bad(format!("{path}: {e}"));
            return None;
        }
    };
    if page.id != it.id || page.kind != it.kind {
        bad(format!(
            "{path}: {} says {}/{}, expected {key}",
            if found.section {
                "a marker"
            } else {
                "front matter"
            },
            page.kind,
            page.id
        ));
    }
    if page.spec_hash != it.spec_hash() {
        bad(format!(
            "update the GEM page for {key}: its spec changed (page has {}, code has {}). Edit {path}, then run `cargo run -p gem-check -- --stamp {key}`",
            page.spec_hash,
            it.spec_hash()
        ));
    }
    Some(page)
}

/// The result of the pull-request check.
#[derive(Debug, Default)]
pub struct Report {
    pub problems: Vec<Problem>,
    /// accepted exceptions, printed so a reviewer sees them
    pub notes: Vec<String>,
    /// things added or changed since the base
    pub touched: usize,
    /// everything looked at: the registered things and the pages that only
    /// hold sections
    pub checked: usize,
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
    let tree = Tree::read(root);
    r.problems.extend(section_problems(&tree, items));
    let old = Tree::new(&base.pages);
    for (path, found) in &old.found {
        match &found.page {
            Ok(_) => {}
            // a base page of a thing that no longer exists (a removed kind's
            // pages, say) is compared with nothing: only the pages of today's
            // things must parse on the base
            Err(e)
                if items
                    .iter()
                    .chain(&layout::hosts())
                    .any(|it| it.path() == *path) =>
            {
                r.problems.push(Problem {
                    key: path.clone(),
                    text: format!("the page on the base branch does not parse: {e}"),
                })
            }
            Err(_) => {}
        }
    }
    // a page that only holds sections is checked once it exists
    let hosts = written_hosts(&tree);
    r.checked = items.len() + hosts.len();
    for it in items.iter().chain(&hosts) {
        let page = load(&tree, it, &mut r.problems);
        if bootstrap {
            r.touched += 1;
            continue;
        }
        let bp = old.page(it);
        // moved into a bigger page: it must be written by then
        let place = |t: &Tree| t.found.get(&it.path()).map(|f| f.file.clone());
        let moved = page.is_some() && place(&old) != place(&tree);
        let changed = moved || bp.is_some_and(|b| b.spec_hash != it.spec_hash());
        if bp.is_some() && !changed {
            continue;
        }
        r.touched += 1;
        let Some(page) = page else { continue };
        let (key, path) = (it.key(), place(&tree).unwrap_or_else(|| it.path()));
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

/// The pages that only hold sections and are written already.
fn written_hosts(tree: &Tree) -> Vec<Item> {
    layout::hosts()
        .into_iter()
        .filter(|h| tree.found.contains_key(&h.path()))
        .collect()
}

/// Markers that are wrong, and sections about nothing that exists.
fn section_problems(tree: &Tree, items: &[Item]) -> Vec<Problem> {
    let mut v: Vec<Problem> = tree
        .problems
        .iter()
        .map(|(file, text)| Problem {
            key: file.clone(),
            text: format!("{file}: {text}"),
        })
        .collect();
    let known: std::collections::BTreeSet<String> = items.iter().map(Item::path).collect();
    for (path, f) in &tree.found {
        if let (true, false, Ok(p)) = (f.section, known.contains(path), &f.page) {
            let key = format!("{}/{}", p.kind, p.id);
            v.push(Problem {
                text: format!(
                    "{}: the section {key} is about nothing registered. Remove it, or correct its name",
                    f.file
                ),
                key,
            });
        }
    }
    v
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
    let tree = Tree::read(root);
    a.stale = section_problems(&tree, items);
    let mut known = std::collections::BTreeSet::new();
    let hosts = written_hosts(&tree);
    for it in items.iter().chain(&hosts) {
        known.insert(it.path());
        let mut p = Vec::new();
        load(&tree, it, &mut p);
        for x in p {
            if x.text.starts_with("no GEM ") {
                a.missing.push(x);
            } else {
                a.stale.push(x);
            }
        }
        if tree.page(it).is_some_and(|p| p.body.contains(TODO_MARK)) {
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

/// Writes a stub for every item with no page. A section of a page that exists
/// gets none: it is written into that page by hand. Returns the paths written.
pub fn seed(root: &Path, items: &[Item]) -> std::io::Result<Vec<String>> {
    let mut written = Vec::new();
    let tree = Tree::read(root);
    for it in items {
        let rel = it.path();
        let full = root.join(&rel);
        // has a page, is a section, or belongs in a page that is there
        let home = layout::home(it).map(|(k, id)| Item::new(k, id, "", String::new()).path());
        if tree.found.contains_key(&rel) || home.is_some_and(|h| tree.found.contains_key(&h)) {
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
    base: Option<&Page>,
    text_unchanged: Option<&str>,
) -> Result<String, String> {
    let tree = Tree::read(root);
    let found = tree
        .found
        .get(&it.path())
        .ok_or_else(|| format!("no page at {}; run `seed` first", it.path()))?;
    let rel = found.file.clone();
    let text = read(root, &rel).ok_or_else(|| format!("cannot read {rel}"))?;
    let page = found.page.as_ref().map_err(|e| format!("{rel}: {e}"))?;
    if page.body.contains(TODO_MARK) {
        return Err(format!("{rel} is still a stub: write the page first"));
    }
    let reason = text_unchanged.map(str::trim);
    if let Some(r) = reason
        && (r.is_empty() || r.contains('\n'))
    {
        return Err("--text-unchanged needs a one-line reason".into());
    }
    let same = base.is_some_and(|b| b.body == page.body);
    if same && reason.is_none() {
        return Err(format!(
            "{rel}: the text equals the base branch's. Update it for the change, or pass --text-unchanged \"reason\" if the change needs no doc change"
        ));
    }
    let reason = if same { reason } else { None };
    let new = if found.section {
        section::restamp(&text, it.kind, &it.id, &it.spec_hash(), reason)
            .ok_or_else(|| format!("{rel}: no marker for {} to stamp", it.key()))?
    } else {
        // the whole file: `page` has its sections taken out
        Page::parse(&text)?.stamped(&it.spec_hash(), reason)
    };
    std::fs::write(root.join(&rel), new).map_err(|e| e.to_string())?;
    Ok(rel)
}

/// Stamps every page of `kind` whose `spec_hash` is stale, one `stamp` each,
/// with the same refusals (stub, text equal to the base's without a reason).
/// A change that touches the spec of every thing of one kind (a new optional
/// property on all tools) then needs one command with one reason, not one per
/// page. Pages already current are left alone. `base` holds the base branch's
/// pages. Stops at the first refusal and names it;
/// pages stamped before it stay stamped.
pub fn stamp_stale(
    root: &Path,
    items: &[Item],
    kind: &str,
    base: &Base,
    text_unchanged: Option<&str>,
) -> Result<Vec<String>, String> {
    if !items.iter().any(|i| i.kind == kind) {
        return Err(format!("no registered things of kind {kind}"));
    }
    let mut done = Vec::new();
    let (tree, old) = (Tree::read(root), Tree::new(&base.pages));
    for it in items.iter().filter(|i| i.kind == kind) {
        let current = tree.page(it).is_some_and(|p| p.spec_hash == it.spec_hash());
        if current {
            continue;
        }
        done.push(stamp(root, it, old.page(it), text_unchanged)?);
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
        .filter(|l| l.ends_with(".md") && !l.ends_with("README.md"))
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
