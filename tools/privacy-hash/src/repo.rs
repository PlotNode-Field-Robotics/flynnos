//! Walk a git repository and its GitHub text with a [`Blob`].
//!
//! Only `git` is used (as a program), and results carry locations, never the
//! text that matched.

use crate::Blob;
use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

/// Files bigger than this are skipped (and counted).
pub const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
/// How many matching objects get their first commit looked up.
const MAX_COMMIT_LOOKUPS: usize = 100;
/// The one identity this repository commits under (public, see `CLAUDE.md`).
pub const OWNER_NAME: &str = "Joshua Bryan";
const OWNER_EMAIL: &str = "45343084+rafe-walker@users.noreply.github.com";
/// Addresses of GitHub's and Claude's automation.
const SERVICE_EMAILS: [&str; 2] = ["noreply@github.com", "noreply@anthropic.com"];

/// Where a match is. No variant holds matched text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// A line of a file's content. `path` is `None` when the file's own name
    /// also matches (so the name is withheld).
    File {
        path: Option<String>,
        blob: String,
        line: usize,
        count: usize,
        commit: Option<String>,
    },
    /// A file or directory name. The name itself is withheld.
    Name {
        object: String,
        count: usize,
        commit: Option<String>,
    },
    /// A commit message.
    CommitMessage {
        commit: String,
        line: usize,
        count: usize,
    },
    /// An annotated tag's message. `object` is the tag object.
    TagMessage {
        object: String,
        line: usize,
        count: usize,
    },
    /// A branch or tag name. The name itself is withheld.
    RefName {
        kind: &'static str,
        object: String,
        count: usize,
    },
    /// A name or email on a commit or an annotated tag.
    Identity {
        object: String,
        who: &'static str,
        field: &'static str,
        count: usize,
    },
    /// GitHub text, labelled by the caller (for example `PR #7 title+body`).
    Text {
        label: String,
        line: usize,
        count: usize,
    },
}

/// The outcome of a scan.
#[derive(Debug, Default)]
pub struct Scan {
    pub places: Vec<Place>,
    pub commits: usize,
    pub files: usize,
    pub skipped_binary: usize,
    pub skipped_large: usize,
    pub text_records: usize,
    /// Text records dropped because their label was not one of the known shapes.
    pub text_dropped: usize,
}

impl Scan {
    /// What was not read, in words. Counts only, and they depend on the
    /// repository alone (never on what matched), so they may be printed in
    /// public. `None` when every file was read.
    pub fn not_scanned(&self) -> Option<String> {
        let (binary, large) = (self.skipped_binary, self.skipped_large);
        (binary + large > 0).then(|| {
            format!(
                "not fully scanned: {} file version(s) skipped ({binary} binary, {large} over {} MiB)",
                binary + large,
                MAX_FILE_BYTES / (1024 * 1024)
            )
        })
    }

    /// Total matches (a line with two matching entries counts twice).
    pub fn matches(&self) -> usize {
        self.places
            .iter()
            .map(|p| match p {
                Place::File { count, .. }
                | Place::Name { count, .. }
                | Place::CommitMessage { count, .. }
                | Place::TagMessage { count, .. }
                | Place::RefName { count, .. }
                | Place::Identity { count, .. }
                | Place::Text { count, .. } => *count,
            })
            .sum()
    }
}

fn git(repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out.stdout)
}

/// The oldest commit (on any ref) that added `object`, if git can tell.
fn first_commit(repo: &Path, object: &str) -> Option<String> {
    let out = git(
        repo,
        &[
            "log",
            "--all",
            "--format=%H",
            &format!("--find-object={object}"),
        ],
    )
    .ok()?;
    String::from_utf8_lossy(&out)
        .lines()
        .last()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// How many entries match anywhere in `text`.
fn total(blob: &Blob, text: &str) -> usize {
    blob.scan(text).iter().map(|h| h.count).sum()
}

/// Scan the name and email of an author, committer or tagger. The owner's
/// commit email and name are meant to be public, so they are not findings (any
/// other name beside that email is read); GitHub's and Claude's addresses are
/// not either, but the name next to them is still read.
fn scan_identity(
    blob: &Blob,
    object: &str,
    who: &'static str,
    name: &str,
    email: &str,
    into: &mut Scan,
) {
    let owner = email == OWNER_EMAIL;
    let service =
        SERVICE_EMAILS.contains(&email) || email.ends_with("[bot]@users.noreply.github.com");
    for (field, value) in [("name", name), ("email", email)] {
        let public = match field {
            "name" => owner && value == OWNER_NAME,
            _ => owner || service,
        };
        let count = total(blob, value);
        if count > 0 && !public {
            into.places.push(Place::Identity {
                object: object.to_string(),
                who,
                field,
                count,
            });
        }
    }
}

/// An annotated tag object: its own name, the tagger and the message.
/// `tag_refs` are the tag names already read from the refs.
fn scan_tag(blob: &Blob, object: &str, raw: &str, tag_refs: &HashSet<String>, into: &mut Scan) {
    let (headers, message) = raw.split_once("\n\n").unwrap_or((raw, ""));
    for line in headers.lines() {
        if let Some(name) = line.strip_prefix("tag ") {
            let count = total(blob, name);
            if count > 0 && !tag_refs.contains(name) {
                into.places.push(Place::RefName {
                    kind: "tag",
                    object: object.to_string(),
                    count,
                });
            }
        } else if let Some(tagger) = line.strip_prefix("tagger ") {
            // `Name <email> time zone`
            let (name, rest) = tagger.split_once('<').unwrap_or((tagger, ""));
            let email = rest.split_once('>').map_or(rest, |(e, _)| e);
            scan_identity(blob, object, "tagger", name.trim(), email, into);
        }
    }
    for h in blob.scan(message) {
        into.places.push(Place::TagMessage {
            object: object.to_string(),
            line: h.line,
            count: h.count,
        });
    }
}

/// Branch and tag names. A local branch and its remote copy are read once.
/// Returns the tag names.
fn scan_ref_names(repo: &Path, blob: &Blob, into: &mut Scan) -> Result<HashSet<String>, String> {
    let refs = git(repo, &["for-each-ref", "--format=%(objectname) %(refname)"])?;
    let mut seen: HashSet<(&str, String)> = HashSet::new();
    let mut tags = HashSet::new();
    for line in String::from_utf8_lossy(&refs).lines() {
        let Some((object, full)) = line.split_once(' ') else {
            continue;
        };
        let (kind, name) = if let Some(name) = full.strip_prefix("refs/tags/") {
            ("tag", name)
        } else if let Some(name) = full.strip_prefix("refs/heads/") {
            ("branch", name)
        } else if let Some(rest) = full.strip_prefix("refs/remotes/") {
            ("branch", rest.split_once('/').map_or(rest, |(_, n)| n))
        } else {
            ("ref", full)
        };
        if kind == "tag" {
            tags.insert(name.to_string());
        }
        let count = total(blob, name);
        if count > 0 && seen.insert((kind, name.to_string())) {
            into.places.push(Place::RefName {
                kind,
                object: object.to_string(),
                count,
            });
        }
    }
    Ok(tags)
}

/// The text of a file that starts with a UTF-16 byte order mark. A UTF-32 LE
/// mark starts with the same two bytes; that file is not UTF-16.
fn utf16_text(bytes: &[u8]) -> Option<String> {
    let (little, rest) = match bytes {
        [0xFF, 0xFE, 0, 0, ..] => return None,
        [0xFF, 0xFE, rest @ ..] => (true, rest),
        [0xFE, 0xFF, rest @ ..] => (false, rest),
        _ => return None,
    };
    let units = rest.chunks_exact(2).map(|c| {
        let c = [c[0], c[1]];
        if little {
            u16::from_le_bytes(c)
        } else {
            u16::from_be_bytes(c)
        }
    });
    Some(
        char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect(),
    )
}

/// Scan every ref of the repository at `repo`: branch and tag names, commit and
/// tag messages and identities, every file name and every file's content in all
/// of history.
pub fn scan_repo(repo: &Path, blob: &Blob, into: &mut Scan) -> Result<(), String> {
    let tag_refs = scan_ref_names(repo, blob, into)?;

    // Commits: `sha, author, email, committer, email, message`, then NUL.
    let log = git(
        repo,
        &[
            "log",
            "--all",
            "-z",
            "--format=%H%x1f%an%x1f%ae%x1f%cn%x1f%ce%x1f%B",
        ],
    )?;
    for rec in log.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let text = String::from_utf8_lossy(rec);
        let fields: Vec<&str> = text.splitn(6, '\u{1f}').collect();
        let [sha, author, author_email, committer, committer_email, msg] = fields[..] else {
            return Err("unexpected git log output".into());
        };
        let sha = sha.trim();
        into.commits += 1;
        scan_identity(blob, sha, "author", author, author_email, into);
        scan_identity(blob, sha, "committer", committer, committer_email, into);
        for h in blob.scan(msg) {
            into.places.push(Place::CommitMessage {
                commit: sha.to_string(),
                line: h.line,
                count: h.count,
            });
        }
    }

    // Every reachable object, with a path for blobs and trees.
    let listing = git(repo, &["rev-list", "--objects", "--all"])?;
    let mut objects: Vec<(String, Option<String>)> = Vec::new();
    for line in String::from_utf8_lossy(&listing).lines() {
        match line.split_once(' ') {
            Some((sha, path)) => objects.push((sha.to_string(), Some(path.to_string()))),
            None if !line.is_empty() => objects.push((line.to_string(), None)),
            None => {}
        }
    }

    // Contents: each blob once, through one `git cat-file --batch`.
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run git cat-file: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let wanted: Vec<String> = objects.iter().map(|(s, _)| s.clone()).collect();
    let writer = std::thread::spawn(move || {
        for sha in wanted {
            if writeln!(stdin, "{sha}").is_err() {
                break;
            }
        }
    });
    let mut out = BufReader::new(child.stdout.take().ok_or("no stdout")?);
    let paths: BTreeMap<&str, Option<&str>> = objects
        .iter()
        .map(|(s, p)| (s.as_str(), p.as_deref()))
        .collect();
    let mut content_hits: Vec<(String, Option<String>, usize, usize)> = Vec::new();
    let mut header = String::new();
    let mut tags: HashSet<String> = HashSet::new();
    loop {
        header.clear();
        if out.read_line(&mut header).map_err(|e| e.to_string())? == 0 {
            break;
        }
        let mut f = header.split_whitespace();
        let (Some(sha), Some(kind), Some(size)) = (f.next(), f.next(), f.next()) else {
            continue; // "<sha> missing"
        };
        let size: u64 = size
            .parse()
            .map_err(|_| "bad cat-file header".to_string())?;
        if (kind != "blob" && kind != "tag") || size > MAX_FILE_BYTES {
            if kind == "blob" {
                into.skipped_large += 1;
            }
            std::io::copy(&mut (&mut out).take(size + 1), &mut std::io::sink())
                .map_err(|e| e.to_string())?;
            continue;
        }
        let mut buf = vec![0u8; size as usize + 1];
        out.read_exact(&mut buf).map_err(|e| e.to_string())?;
        buf.pop();
        if kind == "tag" {
            tags.insert(sha.to_string());
            scan_tag(blob, sha, &String::from_utf8_lossy(&buf), &tag_refs, into);
            continue;
        }
        into.files += 1;
        let text = match utf16_text(&buf) {
            Some(text) => text.into(),
            None if buf.iter().take(8000).any(|b| *b == 0) => {
                into.skipped_binary += 1;
                continue;
            }
            None => String::from_utf8_lossy(&buf),
        };
        let path = paths.get(sha).copied().flatten().map(str::to_string);
        for h in blob.scan(&text) {
            content_hits.push((sha.to_string(), path.clone(), h.line, h.count));
        }
    }
    let _ = writer.join();
    let _ = child.wait();

    // Names, after the contents: a tag object is listed under its tag name,
    // which is not a file name.
    let mut flagged_paths: HashSet<String> = HashSet::new();
    let mut seen_paths: HashSet<&str> = HashSet::new();
    let mut name_hits: Vec<(String, usize)> = Vec::new();
    for (sha, path) in &objects {
        let Some(path) = path else { continue };
        if tags.contains(sha) || !seen_paths.insert(path.as_str()) {
            continue;
        }
        let n = total(blob, path);
        if n > 0 {
            flagged_paths.insert(path.clone());
            name_hits.push((sha.clone(), n));
        }
    }

    // Look up where each matching object first appeared, within a budget.
    let mut lookups = 0usize;
    let mut commit_of: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut lookup = |sha: &str| -> Option<String> {
        if let Some(c) = commit_of.get(sha) {
            return c.clone();
        }
        let c = if lookups < MAX_COMMIT_LOOKUPS {
            lookups += 1;
            first_commit(repo, sha)
        } else {
            None
        };
        commit_of.insert(sha.to_string(), c.clone());
        c
    };
    for (object, count) in name_hits {
        let commit = lookup(&object);
        into.places.push(Place::Name {
            object,
            count,
            commit,
        });
    }
    for (blob_sha, path, line, count) in content_hits {
        let commit = lookup(&blob_sha);
        let path = path.filter(|p| !flagged_paths.contains(p));
        into.places.push(Place::File {
            path,
            blob: blob_sha,
            line,
            count,
            commit,
        });
    }
    Ok(())
}

/// A label is made by the workflow and must be one of these shapes, so
/// nothing but a kind and a number ever reaches a report:
/// `^(PR|issue|comment on|review comment on PR|review on PR|release) #\d+( title\+body)?$`.
pub fn valid_label(label: &str) -> bool {
    for prefix in [
        "PR",
        "issue",
        "comment on",
        "review comment on PR",
        "review on PR",
        "release",
    ] {
        let Some(rest) = label
            .strip_prefix(prefix)
            .and_then(|r| r.strip_prefix(" #"))
        else {
            continue;
        };
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && matches!(&rest[digits..], "" | " title+body") {
            return true;
        }
    }
    false
}

/// Scan a records file: `label NUL text NUL label NUL text NUL ...`. A record
/// whose label is not a [`valid_label`] is dropped (and counted).
pub fn scan_records(bytes: &[u8], blob: &Blob, into: &mut Scan) {
    let mut it = bytes.split(|b| *b == 0);
    while let (Some(label), Some(text)) = (it.next(), it.next()) {
        let label = String::from_utf8_lossy(label).into_owned();
        if !valid_label(&label) {
            into.text_dropped += 1;
            continue;
        }
        into.text_records += 1;
        let text = String::from_utf8_lossy(text);
        for h in blob.scan(&text) {
            into.places.push(Place::Text {
                label: label.clone(),
                line: h.line,
                count: h.count,
            });
        }
    }
}

/// Zero-width, bidi and other format characters that can hide or reorder text.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' | '\u{2028}' | '\u{2029}')
}

/// A path as a markdown code span with control characters written out, so a
/// hostile name cannot add lines, links or mentions to a report.
pub fn esc_path(path: &str) -> String {
    let mut clean = String::new();
    for c in path.chars() {
        if c.is_control() || is_invisible(c) {
            clean.push_str(&format!("\\u{{{:x}}}", c as u32));
        } else {
            clean.push(c);
        }
    }
    let mut longest = 0;
    let mut run = 0;
    for c in clean.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat(longest + 1);
    format!("{fence} {clean} {fence}")
}

/// The report: where, never what. Lists places until `max_bytes` would be
/// passed (GitHub bodies stop at 65,536 characters), then says how many more.
pub fn report(scan: &Scan, max_bytes: usize) -> String {
    let short = |s: &str| s.chars().take(12).collect::<String>();
    let first = |c: &Option<String>| {
        c.as_deref()
            .map_or("first commit unknown".to_string(), |c| {
                format!("first in commit {}", short(c))
            })
    };
    let mut out = String::new();
    out.push_str(&format!(
        "{} match(es) in {} place(s). Scanned {} commit message(s), {} file version(s) ({} binary and {} oversized skipped) and {} GitHub text record(s) ({} dropped for a bad label).\n\n",
        scan.matches(),
        scan.places.len(),
        scan.commits,
        scan.files,
        scan.skipped_binary,
        scan.skipped_large,
        scan.text_records,
        scan.text_dropped
    ));
    if let Some(note) = scan.not_scanned() {
        out.push_str(&format!("This repository was {note}.\n\n"));
    }
    out.push_str("The matched text is never shown. Look at each place yourself.\n\n");
    // Room for the closing note.
    let budget = max_bytes.saturating_sub(120);
    let mut listed = 0;
    for p in &scan.places {
        let line = match p {
            Place::File {
                path,
                blob,
                line,
                count,
                commit,
            } => format!(
                "- file content: {} line {line} (blob {}, {}; {count} match(es))\n",
                path.as_deref().map_or(
                    "[path withheld: its name matches too]".to_string(),
                    esc_path
                ),
                short(blob),
                first(commit)
            ),
            Place::Name {
                object,
                count,
                commit,
            } => format!(
                "- a file or directory name (withheld; git object {}, {}; {count} match(es))\n",
                short(object),
                first(commit)
            ),
            Place::CommitMessage {
                commit,
                line,
                count,
            } => {
                format!(
                    "- commit message: commit {} line {line} ({count} match(es))\n",
                    short(commit)
                )
            }
            Place::TagMessage {
                object,
                line,
                count,
            } => format!(
                "- tag message: tag object {} line {line} ({count} match(es))\n",
                short(object)
            ),
            Place::RefName {
                kind,
                object,
                count,
            } => format!(
                "- a {kind} name (withheld; it points at git object {}; {count} match(es))\n",
                short(object)
            ),
            Place::Identity {
                object,
                who,
                field,
                count,
            } => format!(
                "- {who} {field}: git object {} ({count} match(es))\n",
                short(object)
            ),
            Place::Text { label, line, count } => {
                format!("- {label}: line {line} ({count} match(es))\n")
            }
        };
        if out.len() + line.len() > budget {
            break;
        }
        out.push_str(&line);
        listed += 1;
    }
    if listed < scan.places.len() {
        out.push_str(&format!(
            "- ... and {} more place(s) (the report stops at {max_bytes} bytes)\n",
            scan.places.len() - listed
        ));
    }
    out
}
