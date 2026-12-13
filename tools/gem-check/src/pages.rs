//! The page file: a front-matter block of `key: value` lines between `---`
//! lines, then Markdown. No YAML parser: values are single-line text.

use crate::{DIR, surface::Item};
use flynnos_gem_pages::section;
use std::collections::BTreeMap;
use std::path::Path;

/// A page that still carries this is a stub.
pub const TODO_MARK: &str = "TODO: write";

#[derive(Debug, PartialEq, Eq)]
pub struct Page {
    pub id: String,
    pub kind: String,
    pub summary: String,
    pub spec_hash: String,
    /// `text_unchanged: <reason>`: this change needs no text update (the
    /// hash was stamped with `--text-unchanged`). Honoured once, see `lib.rs`.
    pub text_unchanged: Option<String>,
    /// `checked: <hash> by <who>`: a second AI read exactly this text.
    pub checked: Option<String>,
    /// everything after the closing `---`
    pub body: String,
}

impl Page {
    pub fn parse(text: &str) -> Result<Page, String> {
        // CRLF files (an editor, a Windows checkout) are the same page
        let text = text.replace("\r\n", "\n");
        let rest = text
            .strip_prefix("---\n")
            .ok_or("page must start with a --- front-matter block")?;
        let (head, body) = rest
            .split_once("\n---\n")
            .ok_or("front matter is not closed with ---")?;
        let opt = |k: &str| {
            head.lines()
                .find_map(|l| l.strip_prefix(k).and_then(|v| v.strip_prefix(": ")))
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let get = |k: &str| {
            head.lines()
                .find_map(|l| l.strip_prefix(k).and_then(|v| v.strip_prefix(": ")))
                .map(|v| v.trim().to_string())
                .ok_or_else(|| format!("front matter lacks `{k}`"))
        };
        Ok(Page {
            id: get("id")?,
            kind: get("kind")?,
            summary: get("summary")?,
            spec_hash: get("spec_hash")?,
            text_unchanged: opt("text_unchanged"),
            checked: opt("checked"),
            body: body.to_string(),
        })
    }

    /// The page text with its `spec_hash` line replaced.
    pub fn with_hash(&self, hash: &str) -> String {
        self.stamped(hash, None)
    }

    /// The whole file with its front matter saying who checked it.
    pub fn checked_by(&self, who: &str) -> String {
        let text = self.stamped(&self.spec_hash, self.text_unchanged.as_deref());
        let line = format!("checked: {} by {who}\n---\n", fingerprint(&text));
        text.replacen("\n---\n", &format!("\n{line}"), 1)
    }

    /// Has someone checked the text as it is now?
    pub fn is_checked(&self) -> bool {
        let text = self.stamped(&self.spec_hash, self.text_unchanged.as_deref());
        self.checked
            .as_ref()
            .is_some_and(|c| c.split(' ').next() == Some(&fingerprint(&text)))
    }

    /// The page text with a new `spec_hash` and `text_unchanged` (None clears
    /// any old reason: a reason belongs to one stamp only).
    pub fn stamped(&self, hash: &str, text_unchanged: Option<&str>) -> String {
        render(
            &self.id,
            &self.kind,
            &self.summary,
            hash,
            text_unchanged,
            &self.body,
        )
    }
}

fn fingerprint(text: &str) -> String {
    let d = disc_sha256::sha256(text.as_bytes());
    d[..8].iter().map(|b| format!("{b:02x}")).collect()
}

fn render(
    id: &str,
    kind: &str,
    summary: &str,
    hash: &str,
    unchanged: Option<&str>,
    body: &str,
) -> String {
    let extra = unchanged
        .map(|r| format!("text_unchanged: {r}\n"))
        .unwrap_or_default();
    format!(
        "---\nid: {id}\nkind: {kind}\nsummary: {summary}\nspec_hash: {hash}\n{extra}---\n{body}"
    )
}

/// What one thing's help looks like in a set of page files: a page of its
/// own, or a section of a bigger page read as if it were a page.
#[derive(Debug)]
pub struct Found {
    pub page: Result<Page, String>,
    /// The file it is in.
    pub file: String,
    pub section: bool,
}

/// Every thing the page files hold, by the path a page of its own would have.
#[derive(Debug, Default)]
pub struct Tree {
    pub found: BTreeMap<String, Found>,
    /// page file -> its whole text
    pub files: BTreeMap<String, String>,
    /// file, what is wrong with its sections
    pub problems: Vec<(String, String)>,
}

impl Tree {
    pub fn new<'a>(files: impl IntoIterator<Item = (&'a String, &'a String)>) -> Tree {
        let mut t = Tree::default();
        let mut sections = Vec::new();
        for (file, text) in files {
            t.files.insert(file.clone(), text.clone());
            let mut page = Page::parse(text);
            if let Ok(p) = &mut page {
                let s = section::split(&p.body);
                p.body = s.own;
                t.problems
                    .extend(s.problems.into_iter().map(|e| (file.clone(), e)));
                sections.extend(s.sections.into_iter().map(|x| (file.clone(), x)));
            }
            t.found.insert(
                file.clone(),
                Found {
                    page,
                    file: file.clone(),
                    section: false,
                },
            );
        }
        for (file, s) in sections {
            if s.is_blank() {
                t.problems.push((
                    file.clone(),
                    format!(
                        "the section {}/{} has a heading and nothing under it. Write it",
                        s.kind, s.id
                    ),
                ));
            }
            let path = format!("{DIR}/{}/{}.md", s.kind, section::slug(&s.id));
            if let Some(other) = t.found.get(&path) {
                t.problems.push((
                    file.clone(),
                    format!(
                        "{}/{} is written twice: here and in {}. Keep one",
                        s.kind, s.id, other.file
                    ),
                ));
                continue;
            }
            t.found.insert(
                path,
                Found {
                    page: Ok(Page {
                        id: s.id,
                        kind: s.kind,
                        summary: s.title,
                        spec_hash: s.hash,
                        text_unchanged: s.text_unchanged,
                        checked: None,
                        body: s.body,
                    }),
                    file,
                    section: true,
                },
            );
        }
        t
    }

    /// The page files under `root`.
    pub fn read(root: &Path) -> Tree {
        let files: BTreeMap<String, String> = list(root)
            .into_iter()
            .filter_map(|rel| {
                let text = std::fs::read_to_string(root.join(&rel)).ok()?;
                Some((rel, text))
            })
            .collect();
        Tree::new(&files)
    }

    /// The page or section of `it`, when there is one that parses.
    pub fn page(&self, it: &Item) -> Option<&Page> {
        self.found.get(&it.path())?.page.as_ref().ok()
    }
}

/// What to start a new page or section from. Printed, never written into the
/// repo: every open spot says [`TODO_MARK`], so it cannot pass as it is.
pub fn outline(it: &Item) -> String {
    let body = crate::quality::outline(it);
    if crate::layout::home(it).is_some() {
        return body;
    }
    let summary = format!("{TODO_MARK}: one line that says more than the name");
    render(&it.id, it.kind, &summary, &it.spec_hash(), None, &body)
}

/// Every page file under `docs/gem` (repo-relative, `/`-separated), the
/// README excluded.
pub fn list(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let top = root.join(DIR);
    let Ok(dirs) = std::fs::read_dir(&top) else {
        return out;
    };
    for d in dirs.flatten() {
        if !d.path().is_dir() {
            continue;
        }
        let Ok(files) = std::fs::read_dir(d.path()) else {
            continue;
        };
        for f in files.flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            if name.ends_with(".md") {
                out.push(format!("{DIR}/{}/{name}", d.file_name().to_string_lossy()));
            }
        }
    }
    out.sort();
    out
}
