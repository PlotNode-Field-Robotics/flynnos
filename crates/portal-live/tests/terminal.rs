//! A terminal session over real pipes, with a local shell standing in for ssh.

use flynnos_ui_core::{KeyPress, Role};
use portal_live::config::CommandSpec;
use portal_live::terminal::Session;
use std::time::{Duration, Instant};

fn sh(script: &str) -> CommandSpec {
    CommandSpec {
        program: "sh".into(),
        args: vec!["-c".into(), script.into()],
    }
}

fn text(s: &Session) -> Vec<String> {
    s.screen()
        .lines
        .iter()
        .map(|l| l.iter().map(|s| s.text.as_str()).collect())
        .collect()
}

fn until(s: &Session, f: impl Fn(&Session) -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if f(s) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out; screen: {:?}", text(s));
}

#[test]
fn output_draws_keys_reach_the_shell_and_the_end_is_reported() {
    // a coloured banner, then the script reads one line and answers it
    let s = Session::start(
        &sh("printf 'hi \\033[31mred\\033[0m\\r\\n'; read a; printf \"got $a\\\\r\\\\n\""),
        "flynn@arcade",
        "ssh",
        40,
        6,
    );
    let mut s = s.unwrap();
    until(&s, |s| text(s)[0] == "hi red");
    let vm = s.screen();
    assert!(vm.live && vm.status == "ssh" && vm.title == "flynn@arcade");
    assert_eq!(vm.lines[0][1].role, Role::Danger);
    assert_eq!(vm.cursor, Some((0, 1)));

    for c in "ok\n".chars() {
        s.send_key(KeyPress::ch(c));
    }
    // the script printed its answer and ended; the screen says so
    until(&s, |s| !s.is_live());
    assert_eq!(text(&s)[1], "got ok");
    let vm = s.screen();
    assert!(!vm.live && vm.status == "session ended");
    assert_eq!(text(&s)[0], "hi red", "the last screen stays readable");
}

#[test]
fn stderr_lines_are_shown_with_a_carriage_return() {
    let s = Session::start(&sh("echo one >&2; echo two >&2"), "x", "ssh", 20, 4).unwrap();
    until(&s, |s| text(s)[1] == "two");
    assert_eq!(text(&s)[0], "one");
}

#[test]
fn a_missing_program_is_an_error_not_a_panic() {
    let spec = CommandSpec {
        program: "/no/such/ssh-for-portal".into(),
        args: vec![],
    };
    let e = Session::start(&spec, "x", "ssh", 20, 4).err().unwrap();
    assert!(e.contains("cannot start"), "{e}");
}
