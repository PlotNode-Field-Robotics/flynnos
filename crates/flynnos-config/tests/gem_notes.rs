//! FT-717: Flynn's notes in the terminal, through the one fixed read-only
//! command. The command is a fake `sudo` and a fake server written into a
//! private folder, handed to the reader as a path (never through the
//! environment). Synthetic notes only.

use flynnos_config::gem_notes::{Door, Fetch, NoNotes, NotesSource, PageNotes};
use flynnos_config::gem_term::{Term, execute, execute_with};
use flynnos_mcp::gem_pages::Page;
use serde_json::{Value, json};
use std::cell::Cell;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn args(w: &[&str]) -> Vec<String> {
    w.iter().map(|s| s.to_string()).collect()
}

/// A private folder for one test.
fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gem-notes-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

const SUDO: &str = r#"D="$(dirname "$0")"
printf '%s\n' "$@" > "$D/sudo.args"
shift 3
exec "$@""#;

/// A server that logs what it is sent and answers request 2 with answer.json.
const SERVER: &str = r#"D="$(dirname "$0")"
echo started > "$D/server.started"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$D/stdin.txt"
  case "$line" in
    *'"id":2'*) cat "$D/answer.json" ;;
  esac
done"#;

struct Rig {
    dir: PathBuf,
    door: Door,
}

fn rig(name: &str, server: &str, answer: &Value) -> Rig {
    let dir = folder(name);
    std::fs::write(dir.join("answer.json"), format!("{answer}\n")).unwrap();
    let sudo = script(&dir, "sudo", SUDO);
    let mcp = script(&dir, "flynnos-mcp", server);
    let door = Door {
        sudo,
        mcp,
        ledger: "/synthetic/ledger.seg".into(),
        user: "flynnos".into(),
        direct: false,
        kill: "/bin/kill".into(),
        root_only: false,
        // far longer than the product's `LIMIT`: the first start of a new
        // script can take seconds on macOS, and the tests that expect an
        // answer are not about the time. The tests of the limit set their own.
        limit: Duration::from_secs(30),
    };
    Rig { dir, door }
}

fn page_answer(marks: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 2, "result": {"isError": false, "structuredContent": {
        "items": [{"id": "@gem/item-kind/bug", "kind": "registry", "fields": {"id": "bug"},
            "flynn_marks": marks}], "view": "summary"}}})
}

fn text(rig: &Rig, words: &[&str]) -> String {
    execute_with(&args(words), &Term::plain(80, "gem"), &rig.door)
        .unwrap()
        .text(false)
}

fn plain(words: &[&str]) -> String {
    execute(&args(words), &Term::plain(80, "gem"))
        .unwrap()
        .text(false)
}

fn alive(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        // the state is the field after the name in brackets; Z is a zombie
        Ok(s) => s
            .rsplit(')')
            .next()
            .is_some_and(|r| !r.trim_start().starts_with('Z')),
        Err(_) => false,
    }
}

#[test]
fn his_notes_come_at_the_end_of_the_page() {
    let marks = json!({"prov": "flynn", "label": "x", "favourite": true, "marks": [
        {"how": "note on the whole page", "note": "Compare with the task page."},
        {"how": "note on these words", "words": "For a new thing you want, use a build",
         "note": "Good rule of thumb"},
        {"how": "highlighted yellow", "words": "steps that make it happen"},
        {"how": "underlined", "words": "old words", "place": "not found in the page text"}],
        "left_out": 2});
    let r = rig("normal", SERVER, &page_answer(marks));
    let t = text(&r, &["bug"]);
    let base = plain(&["bug"]);
    // the page is the same before its notes
    let (head, _) = base.rsplit_once("\n\n").unwrap();
    assert!(t.starts_with(head), "{t}");
    let at = t.find("YOUR NOTES").expect("notes");
    assert!(at > t.find("SEE ALSO").unwrap_or(0));
    let notes = &t[at..];
    assert!(
        notes.contains(
            "       On \"For a new thing you want, use a build\":\n       Good rule of thumb"
        ),
        "{notes}"
    );
    assert!(notes.contains("On the whole page:\n       Compare with the task page."));
    assert!(notes.contains("Highlighted yellow: \"steps that make it happen\""));
    assert!(notes.contains("Underlined: \"old words\" (not found in the page text)"));
    assert!(notes.contains("favourite") && notes.contains("2 more not shown"));
    // and the closing line still ends the page
    assert!(
        t.trim_end()
            .ends_with(&base.trim_end()[base.trim_end().rfind('\n').unwrap()..])
    );
    // nothing typed is in the command, the key is a page this program has
    let sudo_args = std::fs::read_to_string(r.dir.join("sudo.args")).unwrap();
    let mcp = r.door.mcp.display();
    assert_eq!(
        sudo_args,
        format!(
            "-n\n-u\nflynnos\n{mcp}\n--data\n/synthetic/ledger.seg\n--read-only\ntrue\n--allow-tools\nget\n--join\n"
        )
    );
    let sent = std::fs::read_to_string(r.dir.join("stdin.txt")).unwrap();
    assert!(
        sent.contains("@gem/item-kind/bug") && sent.contains("\"fields\":[\"id\"]"),
        "{sent}"
    );
}

#[test]
fn a_page_without_marks_or_without_a_door_is_the_page_alone() {
    let r = rig("none", SERVER, &page_answer(Value::Null));
    assert_eq!(text(&r, &["bug"]), plain(&["bug"]));
    // marks that are empty say nothing
    let r = rig(
        "empty",
        SERVER,
        &page_answer(json!({"prov": "flynn", "marks": []})),
    );
    assert_eq!(text(&r, &["bug"]), plain(&["bug"]));
}

#[test]
fn a_refusal_says_nothing() {
    // sudo -n without the right: exit 1, no output
    let dir = folder("refused");
    let sudo = script(&dir, "sudo", "exit 1");
    let mut r = rig("refused2", SERVER, &page_answer(Value::Null));
    r.door.sudo = sudo;
    assert_eq!(text(&r, &["bug"]), plain(&["bug"]));
    assert!(!r.dir.join("server.started").exists());
    // the service refusing the read is quiet too
    let denied = json!({"jsonrpc": "2.0", "id": 2, "result": {"isError": true, "content": []}});
    let r = rig("denied", SERVER, &denied);
    assert_eq!(text(&r, &["bug"]), plain(&["bug"]));
}

#[test]
fn no_door_on_this_machine_starts_nothing() {
    let r = rig("absent", SERVER, &page_answer(Value::Null));
    let mut d = r.door.clone();
    d.root_only = true; // the fake files belong to this user, not to root
    assert!(!d.usable());
    d.root_only = false;
    d.mcp = r.dir.join("missing");
    assert!(!d.usable());
    // the real door is not there on a machine without the programs
    if !Path::new("/usr/local/bin/flynnos-mcp").exists() {
        assert!(Door::system().is_none());
    }
}

#[test]
fn dead_garbage_and_huge_answers_give_the_one_line() {
    let line = "Your notes could not be read (FlynnOS did not answer)";
    for (name, server) in [
        ("dead", "exit 2".to_string()),
        (
            "garbage",
            "echo 'not json'; echo '{\"id\":3}'; sleep 1".to_string(),
        ),
        (
            "huge",
            "head -c 3000000 /dev/zero | tr '\\0' 'a'; echo; sleep 1".to_string(),
        ),
    ] {
        let mut r = rig(name, &server, &Value::Null);
        r.door.limit = Duration::from_millis(1500);
        let started = Instant::now();
        let t = text(&r, &["bug"]);
        assert!(started.elapsed() < Duration::from_millis(3000), "{name}");
        let base = plain(&["bug"]);
        assert!(t.contains(line), "{name}: {t}");
        assert_eq!(t.replace(&format!("{line}\n\n"), ""), base, "{name}");
    }
}

#[test]
fn a_slow_service_is_stopped_and_nothing_is_left_behind() {
    let server = r#"D="$(dirname "$0")"
sleep 30 &
echo $! > "$D/sleep.pid"
echo $$ > "$D/server.pid"
wait"#;
    let mut r = rig("slow", server, &Value::Null);
    r.door.limit = Duration::from_millis(600);
    let started = Instant::now();
    let t = text(&r, &["bug"]);
    let took = started.elapsed();
    assert!(took < Duration::from_millis(2500), "{took:?}");
    assert!(t.contains("could not be read (FlynnOS did not answer)"));
    if cfg!(target_os = "linux") {
        for f in ["sleep.pid", "server.pid"] {
            let pid: u32 = std::fs::read_to_string(r.dir.join(f))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            assert!(!alive(pid), "{f} {pid} is still running");
        }
    }
}

#[test]
fn a_command_that_ignores_its_input_closing_is_still_stopped() {
    let server = r#"D="$(dirname "$0")"
trap '' TERM HUP INT
echo $$ > "$D/server.pid"
while true; do sleep 1; done"#;
    let mut r = rig("stubborn", server, &Value::Null);
    r.door.limit = Duration::from_millis(500);
    let _ = text(&r, &["bug"]);
    if cfg!(target_os = "linux") {
        let pid: u32 = std::fs::read_to_string(r.dir.join("server.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(!alive(pid));
    }
}

#[test]
fn escape_codes_in_a_note_never_reach_the_screen() {
    let marks = json!({"favourite": false, "marks": [
        {"how": "note on these words", "words": "steps\u{1b}[31m that", "note": "red\u{1b}[2J\u{202e}text\u{7}"}]});
    let r = rig("escape", SERVER, &page_answer(marks));
    let t = text(&r, &["bug"]);
    assert!(t.contains("YOUR NOTES"));
    assert!(
        !t.contains('\u{1b}') && !t.contains('\u{202e}') && !t.contains('\u{7}'),
        "{t:?}"
    );
    assert!(t.contains("red[2Jtext"));
}

#[test]
fn the_front_page_lists_his_favourites_only_when_there_are_any() {
    let answer = json!({"jsonrpc": "2.0", "id": 2, "result": {"isError": false, "structuredContent": {
        "items": [{"id": "@gem", "kind": "registry",
            "fields": {"favourites": ["item-kind/bug", "item-kind/no-such-page", "item-kind/task"]}}]}}});
    let r = rig("fav", SERVER, &answer);
    let t = text(&r, &[]);
    assert!(t.contains("  Favourites  bug · task"), "{t}");
    let sent = std::fs::read_to_string(r.dir.join("stdin.txt")).unwrap();
    assert!(
        sent.contains("\"ids\":[\"@gem\"]") && sent.contains("favourites"),
        "{sent}"
    );
    let none = json!({"jsonrpc": "2.0", "id": 2, "result": {"isError": false, "structuredContent": {
        "items": [{"id": "@gem", "kind": "registry", "fields": {"favourites": []}}]}}});
    let r = rig("nofav", SERVER, &none);
    assert!(!text(&r, &[]).contains("Favourites"));
}

/// Counts what is asked of it.
struct Counting {
    pages: Cell<u32>,
    favourites: Cell<u32>,
}

impl NotesSource for Counting {
    fn page(&self, _: &'static Page) -> Fetch<PageNotes> {
        self.pages.set(self.pages.get() + 1);
        Fetch::Quiet
    }
    fn favourites(&self) -> Fetch<Vec<&'static Page>> {
        self.favourites.set(self.favourites.get() + 1);
        Fetch::Quiet
    }
}

#[test]
fn only_a_found_page_or_the_front_page_asks() {
    let c = Counting {
        pages: Cell::new(0),
        favourites: Cell::new(0),
    };
    let t = Term::plain(80, "gem");
    for w in [
        vec!["list", "terminal"],
        vec!["find", "passkey"],
        vec!["no-such-page-at-all"],
        vec!["bug", "no such part"],
        vec!["--odd"],
        vec!["help"],
        vec!["; rm -rf /"],
    ] {
        let _ = execute_with(&args(&w), &t, &c);
    }
    assert_eq!((c.pages.get(), c.favourites.get()), (0, 0));
    execute_with(&args(&["bug", "fixing"]), &t, &c).unwrap();
    assert_eq!((c.pages.get(), c.favourites.get()), (1, 0));
    execute_with(&args(&[]), &t, &c).unwrap();
    assert_eq!((c.pages.get(), c.favourites.get()), (1, 1));
    // and the plain reader never asks
    let _ = execute_with(&args(&["bug"]), &t, &NoNotes);
}

#[test]
fn an_old_server_that_does_not_know_join_leaves_one_line() {
    // exit code 2 and no output, as flynnos-mcp does for an unknown flag
    let r = rig(
        "oldserver",
        "echo 'flynnos-mcp: unknown argument --join' >&2; exit 2",
        &Value::Null,
    );
    let t = text(&r, &["bug"]);
    assert!(
        t.contains("could not be read (FlynnOS did not answer)"),
        "{t}"
    );
    let head: String = plain(&["bug"]).chars().take(120).collect();
    assert!(t.contains(&head), "the page still shows");
    // the flag is part of the one fixed command
    let argv = r.door.argv();
    assert_eq!(argv.last().map(String::as_str), Some("--join"));
    assert!(!argv.iter().any(|a| a.contains("systemctl")));
}

#[test]
fn a_command_that_cannot_be_stopped_never_hangs_the_reader() {
    // TERM ignored, and kill(1) refuses: the reader must still come back in
    // about the limit plus the short stop wait, not wait for the command
    let server = r#"D="$(dirname "$0")"
trap '' TERM HUP INT
echo $$ > "$D/server.pid"
while true; do sleep 1; done"#;
    let mut r = rig("unstoppable", server, &Value::Null);
    r.door.kill = "/bin/false".into();
    r.door.limit = Duration::from_millis(300);
    let t0 = Instant::now();
    let t = text(&r, &["bug"]);
    let took = t0.elapsed();
    assert!(took < Duration::from_millis(1200), "{took:?}");
    assert!(t.contains("could not be read"));
    // clean up what the test started
    if let Ok(s) = std::fs::read_to_string(r.dir.join("server.pid")) {
        let _ = std::process::Command::new("/bin/kill")
            .args(["-KILL", s.trim()])
            .status();
    }
}

#[test]
fn only_plain_root_owned_files_in_root_owned_folders_are_trusted() {
    // a real door by the rules: these test files belong to this user, so not
    // root's, so no door
    let mut r = rig("trust", SERVER, &Value::Null);
    assert!(r.door.usable());
    r.door.root_only = true;
    assert!(!r.door.usable());
    // a link is refused even where ownership is not checked
    r.door.root_only = false;
    let link = r.dir.join("sudo-link");
    std::os::unix::fs::symlink(&r.door.sudo, &link).unwrap();
    r.door.sudo = link;
    assert!(!r.door.usable());
}
