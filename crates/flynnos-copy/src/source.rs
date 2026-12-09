//! Reading the two checkouts: the private design repo (owned paths through
//! `flynnos_mirror::read_tree`, plus the rules draft) and, optionally, the
//! read-only public clone that holds the F decisions.

use flynnos_mirror::{Tree, read_tree};
use std::io;
use std::path::Path;

/// Where the rules draft lives in the private repo (not an owned path: it is
/// hand-written; the importer only reads it).
pub const RULES_DRAFT: &str = "docs/design/wake/rules-draft.md";
/// Where the public repo keeps the F series.
pub const PUBLIC_F: &str = "docs/decisions.md";

/// Everything the importer reads, as text.
#[derive(Debug, Clone, Default)]
pub struct Source {
    /// The owned files of the private repo by repo-relative path.
    pub tree: Tree,
    /// `docs/design/wake/rules-draft.md`, when present.
    pub rules_draft: Option<String>,
    /// The public repo's `docs/decisions.md` (the F series), when a public
    /// checkout was given.
    pub public_f: Option<String>,
}

fn read_opt(root: &Path, rel: &str) -> io::Result<Option<String>> {
    let p = root.join(rel);
    match std::fs::symlink_metadata(&p) {
        Ok(m) if m.is_file() => Ok(Some(std::fs::read_to_string(&p)?)),
        Ok(_) => Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Read both checkouts. Nothing is written and no git is run.
pub fn load(design: &Path, public: Option<&Path>) -> io::Result<Source> {
    Ok(Source {
        tree: read_tree(design)?,
        rules_draft: read_opt(design, RULES_DRAFT)?,
        public_f: match public {
            Some(p) => read_opt(p, PUBLIC_F)?,
            None => None,
        },
    })
}
