//! The page file: a front-matter block of `key: value` lines between `---`
//! lines, then Markdown. No YAML parser: values are single-line text.

use crate::{DIR, surface::Item};
use std::path::Path;

/// A page that still carries this is a stub.
pub const TODO_MARK: &str = "TODO: write";

#[derive(Debug, PartialEq, Eq)]
pub struct Page {
    pub id: String,
    pub kind: String,
    pub summary: String,
    pub spec_hash: String,
    /// everything after the closing `---`
    pub body: String,
}

impl Page {
    pub fn parse(text: &str) -> Result<Page, String> {
        let rest = text
            .strip_prefix("---\n")
            .ok_or("page must start with a --- front-matter block")?;
        let (head, body) = rest
            .split_once("\n---\n")
            .ok_or("front matter is not closed with ---")?;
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
            body: body.to_string(),
        })
    }

    /// The page text with its `spec_hash` line replaced.
    pub fn with_hash(&self, hash: &str) -> String {
        render(&self.id, &self.kind, &self.summary, hash, &self.body)
    }
}

fn render(id: &str, kind: &str, summary: &str, hash: &str, body: &str) -> String {
    format!("---\nid: {id}\nkind: {kind}\nsummary: {summary}\nspec_hash: {hash}\n---\n{body}")
}

/// A new stub page for an item.
pub fn stub(it: &Item) -> String {
    let body = format!(
        "\n# {}\n\n{TODO_MARK}: a one-line plain-words explanation, two or three examples, and the why.\n",
        it.id
    );
    render(&it.id, it.kind, &it.summary, &it.spec_hash(), &body)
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
