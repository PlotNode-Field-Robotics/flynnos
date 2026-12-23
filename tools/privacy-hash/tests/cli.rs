//! End to end: the two programs against a throwaway git repository. Every
//! "private" entry here is made up.

use privacy_hash::repo::{MAX_FILE_BYTES, OWNER_NAME};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

const SECRETS: [&str; 5] = ["zorblax", "quuxington", "fakeworth", "7731", "0042"];

fn tmp(tag: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let p = std::env::temp_dir().join(format!(
        "privacy-test-{}-{}-{tag}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&p).unwrap();
    p
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

fn hash_list(list: &str) -> String {
    let dir = tmp("list");
    let f = dir.join("list.txt");
    fs::write(&f, list).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_privacy-hash"))
        .arg(&f)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    // Nothing but the blob on stdout, and no entry anywhere in the output.
    let out = String::from_utf8(o.stdout).unwrap();
    let err = String::from_utf8(o.stderr).unwrap();
    for s in SECRETS {
        assert!(!err.to_lowercase().contains(s));
    }
    // The blob is all hex after its `PH1:<n>:` prefix, so a short numeric entry
    // can appear in it by chance; check the shape instead of searching it.
    assert_eq!(out.trim().lines().count(), 1);
    let blob = out.trim();
    let rest = blob.strip_prefix("PH1:").expect("PH1 prefix");
    let (n, hex) = rest.split_once(':').expect("max words field");
    assert!(n.chars().all(|c| c.is_ascii_digit()));
    assert!(
        hex.chars()
            .all(|c| c.is_ascii_hexdigit() || c == ':' || c == ',')
    );
    out.trim().to_string()
}

fn scan(repo: &Path, blob: Option<&str>, extra: &[&str]) -> (Output, String, String) {
    let dir = tmp("out");
    let (report, status) = (dir.join("report.md"), dir.join("status"));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_privacy-scan"));
    cmd.arg("--repo")
        .arg(repo)
        .arg("--report")
        .arg(&report)
        .arg("--status")
        .arg(&status)
        .args(extra);
    cmd.env_remove("PRIVACY_HASHES");
    if let Some(b) = blob {
        cmd.env("PRIVACY_HASHES", b);
    }
    let o = cmd.output().unwrap();
    let report = fs::read_to_string(&report).unwrap_or_default();
    let status = fs::read_to_string(&status).unwrap_or_default();
    (o, report, status)
}

/// The report names git objects by their 12-digit hex ids, which differ on
/// every run; a short numeric entry can appear inside one by chance. Blank
/// those ids out, then look for the entries in the rest of the text.
fn without_object_ids(s: &str) -> String {
    let mut out = String::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if word.len() == 12 && word.bytes().all(|b| b.is_ascii_hexdigit()) {
            out.push_str("<id>");
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

fn assert_no_secrets(s: &str) {
    let text = without_object_ids(s).to_lowercase();
    for secret in SECRETS {
        assert!(!text.contains(secret), "{secret} leaked into: {s}");
    }
}

/// main: a clean file, a commit message with an entry, a file with an entry that
/// is deleted again, a file whose name has an entry; branch `side`: one more.
fn fixture() -> PathBuf {
    let r = tmp("repo");
    git(&r, &["init", "-q", "-b", "main"]);
    fs::write(r.join("clean.txt"), "nothing to see\n").unwrap();
    git(&r, &["add", "."]);
    git(&r, &["commit", "-q", "-m", "first"]);
    fs::write(r.join("notes.md"), "line one\ncall 7731-0042-FAKE today\n").unwrap();
    git(&r, &["add", "."]);
    git(
        &r,
        &["commit", "-q", "-m", "add notes for Zorblax Quuxington"],
    );
    git(&r, &["rm", "-q", "notes.md"]);
    git(&r, &["commit", "-q", "-m", "remove notes"]);
    git(&r, &["checkout", "-q", "-b", "side"]);
    fs::write(r.join("zorblax-file.txt"), "a quuxington lives here\n").unwrap();
    git(&r, &["add", "."]);
    git(&r, &["commit", "-q", "-m", "side work"]);
    git(&r, &["checkout", "-q", "main"]);
    r
}

#[test]
fn finds_history_branches_names_and_messages_without_printing_them() {
    let blob = hash_list("zorblax quuxington\n7731 0042 fake\nquuxington\nzorblax\n");
    let repo = fixture();
    let (o, report, status) = scan(&repo, Some(&blob), &[]);
    let stdout = String::from_utf8_lossy(&o.stdout).to_string();
    let stderr = String::from_utf8_lossy(&o.stderr).to_string();
    assert!(o.status.success(), "{stderr}");
    assert_eq!(status, "found");
    for text in [&stdout, &stderr, &report] {
        assert_no_secrets(text);
    }
    // The deleted file's line, from history.
    assert!(report.contains("` notes.md ` line 2"), "{report}");
    // The commit message, on main.
    assert!(report.contains("commit message: commit "), "{report}");
    // The side branch's file: its name matches, so the name is withheld.
    assert!(report.contains("[path withheld"), "{report}");
    assert!(
        report.contains("a file or directory name (withheld"),
        "{report}"
    );
    assert!(!report.contains("zorblax-file"));
}

#[test]
fn github_text_records_are_scanned_and_labelled() {
    let blob = hash_list("quuxington\n");
    let repo = fixture();
    let dir = tmp("rec");
    let rec = dir.join("records");
    let mut bytes = Vec::new();
    bytes.extend(b"PR #7 title+body\0Title\nbody mentions Quuxington\0");
    bytes.extend(b"issue #8 title+body\0nothing here\0");
    // A label that is not one of the known shapes is dropped, with its text.
    bytes.extend(b"PR #9 Quuxington\0quuxington\0");
    bytes.extend(b"evil\nlabel\0quuxington\0");
    fs::write(&rec, bytes).unwrap();
    let (o, report, status) = scan(&repo, Some(&blob), &["--records", rec.to_str().unwrap()]);
    assert!(o.status.success());
    assert_eq!(status, "found");
    assert!(
        report.contains("- PR #7 title+body: line 2 (1 match(es))"),
        "{report}"
    );
    assert!(!report.contains("issue #8"));
    assert!(
        report.contains("2 GitHub text record(s) (2 dropped for a bad label)"),
        "{report}"
    );
    // Only "quuxington" is on this list, so only it must stay out of the report.
    assert!(!report.to_lowercase().contains("quuxington"));
}

#[test]
fn a_clean_repository_is_clean() {
    let blob = hash_list("nowhere to be found\n");
    let (o, report, status) = scan(&fixture(), Some(&blob), &[]);
    assert!(o.status.success());
    assert_eq!(status, "clean");
    assert!(report.starts_with("0 match(es) in 0 place(s)"), "{report}");
}

#[test]
fn a_missing_secret_is_a_notice_not_a_failure() {
    let (o, report, status) = scan(&fixture(), None, &[]);
    assert!(o.status.success());
    assert_eq!(status, "skipped");
    assert!(report.is_empty());
    assert!(String::from_utf8_lossy(&o.stdout).contains("::notice::PRIVACY_HASHES is not set"));
    // An empty value counts as missing too.
    let (o, _, status) = scan(&fixture(), Some("  "), &[]);
    assert!(o.status.success());
    assert_eq!(status, "skipped");
}

#[test]
fn a_broken_secret_fails_without_echoing_it() {
    let (o, _, _) = scan(&fixture(), Some("sneaky-value-123"), &[]);
    assert_eq!(o.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&o.stderr).contains("sneaky-value-123"));
}

#[test]
fn binary_files_are_skipped_and_counted() {
    let blob = hash_list("quuxington\n");
    let r = tmp("bin");
    git(&r, &["init", "-q", "-b", "main"]);
    let mut data = b"quuxington".to_vec();
    data.push(0);
    fs::write(r.join("blob.bin"), data).unwrap();
    git(&r, &["add", "."]);
    git(&r, &["commit", "-q", "-m", "binary"]);
    let (o, report, status) = scan(&r, Some(&blob), &[]);
    assert!(o.status.success());
    assert_eq!(status, "partial");
    let line = "not fully scanned: 1 file version(s) skipped (1 binary, 0 over 5 MiB)";
    assert!(report.contains(line), "{report}");
    assert!(String::from_utf8_lossy(&o.stderr).contains(line));
}

#[test]
fn skipped_files_are_reported_beside_matches_too() {
    let blob = hash_list("quuxington\n");
    let r = tmp("skip");
    git(&r, &["init", "-q", "-b", "main"]);
    let big = vec![b'a'; MAX_FILE_BYTES as usize + 1];
    fs::write(r.join("big.txt"), big).unwrap();
    // UTF-32 LE starts like UTF-16 LE; it is not read, so it is counted.
    let mut wide = vec![0xFF, 0xFE, 0, 0];
    wide.extend(
        "Quuxington"
            .chars()
            .flat_map(|c| u32::from(c).to_le_bytes()),
    );
    fs::write(r.join("wide32.txt"), wide).unwrap();
    git(&r, &["add", "."]);
    git(&r, &["commit", "-q", "-m", "for Quuxington"]);
    let (o, report, status) = scan(&r, Some(&blob), &[]);
    assert!(o.status.success());
    assert_eq!(status, "found");
    let line = "not fully scanned: 2 file version(s) skipped (1 binary, 1 over 5 MiB)";
    assert!(report.contains(line), "{report}");
    assert!(String::from_utf8_lossy(&o.stderr).contains(line));
}

#[test]
fn privacy_hash_usage_errors() {
    let o = Command::new(env!("CARGO_BIN_EXE_privacy-hash"))
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    let o = Command::new(env!("CARGO_BIN_EXE_privacy-hash"))
        .arg("/nonexistent/list")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    let dir = tmp("emptylist");
    fs::write(dir.join("l"), "\n---\n").unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_privacy-hash"))
        .arg(dir.join("l"))
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(o.stdout.is_empty());
}

#[test]
fn each_run_picks_a_new_salt() {
    let a = hash_list("zorblax\n");
    let b = hash_list("zorblax\n");
    assert_ne!(a, b);
}

#[test]
fn tag_messages_identities_and_ref_names_are_scanned_without_printing_them() {
    let blob = hash_list("zorblax\nfakeworth\nquuxington\n");
    let r = tmp("meta");
    git(&r, &["init", "-q", "-b", "main"]);
    fs::write(r.join("clean.txt"), "nothing to see\n").unwrap();
    git(&r, &["add", "."]);
    git(&r, &["commit", "-q", "-m", "first"]);
    // The term only in an author's email.
    git(
        &r,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "--author=Test <zorblax@example.invalid>",
            "-m",
            "second",
        ],
    );
    // Only in a tag message; only in a tag name; only in a branch name.
    git(&r, &["tag", "-a", "v1", "-m", "notes\nfor Fakeworth"]);
    git(&r, &["tag", "-a", "quuxington-v2", "-m", "clean"]);
    git(&r, &["branch", "topic/zorblax"]);
    let (o, report, status) = scan(&r, Some(&blob), &[]);
    let stderr = String::from_utf8_lossy(&o.stderr).to_string();
    assert!(o.status.success(), "{stderr}");
    assert_eq!(status, "found");
    for text in [&String::from_utf8_lossy(&o.stdout), &stderr[..], &report] {
        assert_no_secrets(text);
    }
    assert!(report.contains("- author email: git object "), "{report}");
    assert!(report.contains("- tag message: tag object "), "{report}");
    assert!(report.contains(" line 2 (1 match(es))"), "{report}");
    assert!(report.contains("- a tag name (withheld"), "{report}");
    assert!(report.contains("- a branch name (withheld"), "{report}");
    // A tag's name is not reported as a file name.
    assert!(!report.contains("a file or directory name"), "{report}");
    assert!(report.starts_with("4 match(es) in 4 place(s)"), "{report}");
}

#[test]
fn the_repository_commit_identity_and_service_addresses_are_not_findings() {
    let blob = hash_list(&format!("noreply\nquuxington\n{OWNER_NAME}\n"));
    let r = tmp("allowed");
    git(&r, &["init", "-q", "-b", "main"]);
    let owner = format!("{OWNER_NAME} <45343084+rafe-walker@users.noreply.github.com>");
    for author in [
        owner.as_str(),
        "GitHub <noreply@github.com>",
        "Claude <noreply@anthropic.com>",
        "robot <1+robot[bot]@users.noreply.github.com>",
    ] {
        let author = format!("--author={author}");
        git(&r, &["commit", "-q", "--allow-empty", &author, "-m", "x"]);
    }
    let (o, report, status) = scan(&r, Some(&blob), &[]);
    assert!(o.status.success());
    assert_eq!(status, "clean", "{report}");
}

#[test]
fn utf16_files_and_release_records_are_scanned() {
    let blob = hash_list("quuxington\n");
    let r = tmp("utf16");
    git(&r, &["init", "-q", "-b", "main"]);
    let mut data = vec![0xFF, 0xFE];
    data.extend("hi Quuxington".encode_utf16().flat_map(u16::to_le_bytes));
    fs::write(r.join("wide.txt"), data).unwrap();
    git(&r, &["add", "."]);
    git(&r, &["commit", "-q", "-m", "wide"]);
    let rec = tmp("rel").join("records");
    fs::write(&rec, b"release #5 title+body\0v1\nQuuxington\0").unwrap();
    let (o, report, status) = scan(&r, Some(&blob), &["--records", rec.to_str().unwrap()]);
    assert!(o.status.success());
    assert_eq!(status, "found");
    assert!(report.contains("` wide.txt ` line 1"), "{report}");
    assert!(
        report.contains("- release #5 title+body: line 2"),
        "{report}"
    );
    let (stdout, stderr) = (
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr),
    );
    for text in [&stdout[..], &stderr, &report] {
        assert_no_secrets(text);
    }
}

#[test]
fn another_name_beside_the_owner_or_a_service_address_is_a_finding() {
    let blob = hash_list("quuxington\n");
    for email in [
        "45343084+rafe-walker@users.noreply.github.com",
        "noreply@github.com",
    ] {
        let r = tmp("names");
        git(&r, &["init", "-q", "-b", "main"]);
        let author = format!("--author=Quuxington <{email}>");
        git(&r, &["commit", "-q", "--allow-empty", &author, "-m", "x"]);
        let (o, report, status) = scan(&r, Some(&blob), &[]);
        assert!(o.status.success());
        assert_eq!(status, "found", "{report}");
        assert!(report.starts_with("1 match(es) in 1 place(s)"), "{report}");
        assert!(report.contains("- author name: git object "), "{report}");
        assert_no_secrets(&report);
    }
}

#[test]
fn the_owner_name_in_a_file_or_a_message_is_still_found() {
    let blob = hash_list(&format!("{OWNER_NAME}\n"));
    let r = tmp("owner");
    git(&r, &["init", "-q", "-b", "main"]);
    fs::write(r.join("by.txt"), format!("by {OWNER_NAME}\n")).unwrap();
    git(&r, &["add", "."]);
    let message = format!("thanks {OWNER_NAME}");
    git(&r, &["commit", "-q", "-m", &message]);
    let (o, report, status) = scan(&r, Some(&blob), &[]);
    assert!(o.status.success());
    assert_eq!(status, "found");
    assert!(report.contains("` by.txt ` line 1"), "{report}");
    assert!(report.contains("- commit message: commit "), "{report}");
    assert!(report.starts_with("2 match(es) in 2 place(s)"), "{report}");
}

#[test]
fn a_tag_reached_only_through_another_tag_is_scanned() {
    let blob = hash_list("fakeworth\n");
    let r = tmp("nested");
    git(&r, &["init", "-q", "-b", "main"]);
    git(&r, &["commit", "-q", "--allow-empty", "-m", "first"]);
    git(&r, &["tag", "-a", "inner", "-m", "for Fakeworth"]);
    git(&r, &["tag", "-a", "outer", "-m", "clean", "inner"]);
    git(&r, &["tag", "-d", "inner"]);
    let (o, report, status) = scan(&r, Some(&blob), &[]);
    assert!(o.status.success());
    assert_eq!(status, "found", "{report}");
    assert!(report.contains("- tag message: tag object "), "{report}");
    assert!(report.starts_with("1 match(es) in 1 place(s)"), "{report}");
    assert_no_secrets(&report);
}
