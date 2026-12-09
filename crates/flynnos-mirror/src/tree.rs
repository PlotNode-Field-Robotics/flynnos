//! Reading the owned paths of a checked-out design repo, and checking all of
//! them at once. The only file I/O of this crate.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use crate::check::{Verdict, c2_parser_fidelity};
use crate::manifest::{OWNED_DIRS, OWNED_FILES, classify};

/// Format version of the JSON summary (P11).
pub const FORMAT_VERSION: &str = "mirror/1";

/// Owned files by repo-relative path (forward slashes).
pub type Tree = BTreeMap<String, String>;

/// Read every owned file under `root`. Missing files are skipped; symlinks
/// are not followed; a file that is not UTF-8 is an error.
pub fn read_tree(root: &Path) -> io::Result<Tree> {
    let mut tree = Tree::new();
    for f in OWNED_FILES {
        read_one(root, f, &mut tree)?;
    }
    for d in OWNED_DIRS {
        walk(root, d.trim_end_matches('/'), &mut tree)?;
    }
    Ok(tree)
}

fn read_one(root: &Path, rel: &str, tree: &mut Tree) -> io::Result<()> {
    let p = root.join(rel);
    match fs::symlink_metadata(&p) {
        Ok(m) if m.is_file() => {
            tree.insert(rel.to_string(), fs::read_to_string(&p)?);
            Ok(())
        }
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn walk(root: &Path, rel: &str, tree: &mut Tree) -> io::Result<()> {
    let dir = root.join(rel);
    let rd = match fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut names: Vec<String> = Vec::new();
    for entry in rd {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        names.push(name);
    }
    names.sort();
    for name in names {
        let child = format!("{rel}/{name}");
        let m = fs::symlink_metadata(root.join(&child))?;
        if m.is_dir() {
            walk(root, &child, tree)?;
        } else if m.is_file() {
            read_one(root, &child, tree)?;
        }
    }
    Ok(())
}

/// The outcome for one owned file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileReport {
    pub path: String,
    /// `Err` text when the file did not parse.
    pub verdict: Result<Verdict, String>,
}

/// C2 over a whole tree.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TreeReport {
    pub files: Vec<FileReport>,
}

impl TreeReport {
    /// True when every file is identical or differs by formatting only.
    pub fn ok(&self) -> bool {
        self.files
            .iter()
            .all(|f| matches!(&f.verdict, Ok(v) if v.is_ok()))
    }

    /// The JSON summary `flynnos-copy verify` prints: counts per path and
    /// per formatting class, never file contents.
    pub fn summary_json(&self) -> serde_json::Value {
        let mut classes: BTreeMap<&'static str, u64> = BTreeMap::new();
        let mut files = Vec::new();
        for f in &self.files {
            let (label, cls): (&str, Vec<&'static str>) = match &f.verdict {
                Ok(Verdict::Identical) => ("identical", Vec::new()),
                Ok(Verdict::Formatting(c)) => ("formatting", c.iter().map(|c| c.name()).collect()),
                Ok(Verdict::Content(_)) => ("content", Vec::new()),
                Err(_) => ("parse_error", Vec::new()),
            };
            for c in &cls {
                *classes.entry(c).or_insert(0) += 1;
            }
            files.push(serde_json::json!({
                "path": f.path,
                "verdict": label,
                "classes": cls,
            }));
        }
        serde_json::json!({
            "format": FORMAT_VERSION,
            "ok": self.ok(),
            "files": files,
            "classes": classes,
        })
    }
}

/// Run C2 on every owned file of `tree`.
pub fn verify_tree(tree: &Tree) -> TreeReport {
    let files = tree
        .iter()
        .filter(|(p, _)| classify(p).is_some())
        .map(|(p, text)| FileReport {
            path: p.clone(),
            verdict: c2_parser_fidelity(p, text).map_err(|e| e.to_string()),
        })
        .collect();
    TreeReport { files }
}
