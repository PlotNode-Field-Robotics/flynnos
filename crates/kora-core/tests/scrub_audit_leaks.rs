//! Audit fixes: short password names (FT-1560), one writer's private key
//! block and another writer's lines (FT-1561), and passwords with
//! punctuation (FT-1568). Synthetic data only; fake secrets are built at run
//! time from parts.

use kora_core::scrub::{MAX_PEM_GAP, MAX_STREAMS, Scrubber};

fn clean(line: &str) -> String {
    Scrubber::new().clean(line)
}

/// The two halves of a fake password; neither may be left.
const A: &str = "Qm7x";
const B: &str = "Lp2z";

fn gone(line: &str) -> String {
    let out = clean(line);
    assert!(!out.contains(A) && !out.contains(B), "{line} -> {out}");
    out
}

#[test]
fn short_password_names_hide_their_values() {
    let v = [A, B].concat();
    for key in [
        "DB_PASS", "db_pass", "dbPass", "DBPASS", "pass", "PASS", "pw", "PW", "psk", "wifi_psk",
        "wifi-psk", "passcode", "PASSCODE",
    ] {
        gone(&format!("{key}={v}"));
        gone(&format!("start {key}: {v} done"));
        gone(&format!("{{\"{key}\":\"{v}\",\"user\":\"bob\"}}"));
    }
    for flag in ["--pass", "--db-pass", "--psk", "--pw", "--passcode"] {
        let out = gone(&format!("tool {flag} {v} --verbose"));
        assert!(out.ends_with(" --verbose"), "{out}");
    }
    // A number is a password unless the name is just `pass`.
    for key in ["db_pass", "passcode", "psk", "pw"] {
        let out = clean(&format!("{key}=48151623"));
        assert!(!out.contains("48151623"), "{out}");
    }
}

#[test]
fn ordinary_words_with_pass_stay() {
    for line in [
        "bypass: enabled",
        "bypass=true",
        "passed=3 failed=0",
        "compass: north",
        "first pass: ok",
        "second pass: done.",
        "pass=12 fail=0",
        "tests: pass: 12, fail: 0",
        "results pass=12/12",
        "{\"pass\":12,\"fail\":0}",
        "--- PASS: TestThing (0.00s)",
        "ffmpeg -pass 2 -i in.mp4",
        "all tests passed: 14",
    ] {
        assert_eq!(clean(line), line);
    }
}

#[test]
fn a_password_with_punctuation_leaves_no_tail() {
    for c in [",", ";", "&", "}", ",;&}"] {
        let v = format!("{A}{c}{B}");
        for key in ["password", "db_pass", "client_secret", "PGPASSWORD", "psk"] {
            gone(&format!("{key}={v}"));
            gone(&format!("{key}: {v}"));
            gone(&format!("login {key}={v} failed"));
            // one that opens with the punctuation
            gone(&format!("{key}={c}{A}{B} next"));
        }
    }
    assert_eq!(
        clean(&format!("password={A},{B} user=bob")),
        "password=<secret> user=bob"
    );
}

#[test]
fn json_and_url_queries_keep_the_next_field() {
    let v = format!("{A},;}}{B}");
    let out = gone(&format!("{{\"password\": \"{v}\", \"user\": \"bob\"}}"));
    assert!(out.ends_with("\"user\": \"bob\"}"), "{out}");
    let out = clean("{\"password\":48151623,\"user\":\"bob\"}");
    assert!(!out.contains("48151623"), "{out}");
    assert!(out.ends_with(",\"user\":\"bob\"}"), "{out}");
    // a pair inside a JSON string ends with the string
    let out = gone(&format!(
        "{{\"msg\":\"login password={v}\",\"user\":\"bob\"}}"
    ));
    assert!(out.ends_with("\",\"user\":\"bob\"}"), "{out}");
    let out = gone(&format!(
        "GET /login?user=a&password={A};{B},x&next=home HTTP/1.1"
    ));
    assert!(out.ends_with("&next=home HTTP/1.1"), "{out}");
}

#[test]
fn cookie_headers_go_whole() {
    for line in [
        format!("Cookie: theme={A}; sid={B}"),
        format!("Set-Cookie: sid={A}; Path=/{B}; HttpOnly"),
        format!("> cookie: a={A}, b={B}"),
        format!("headers: {{ 'set-cookie': [ 'a={A}; Path=/', 'b={B}' ] }}"),
    ] {
        gone(&line);
    }
    let out = gone(&format!(
        "curl -H \"Cookie: a={A}; b={B}\" http://web.example/x"
    ));
    assert!(out.ends_with("\" http://web.example/x"), "{out}");
    let prose = "loading cookie: session expired, retrying";
    assert_eq!(
        clean("loading cookie: not found"),
        "loading cookie: <secret> found"
    );
    assert!(
        clean(prose).ends_with(" expired, retrying"),
        "{}",
        clean(prose)
    );
}

/// The marker line of a key block, built from parts.
fn marker(which: &str) -> String {
    ["-----", which, " PRIV", "ATE KEY-----"].concat()
}

/// Key body lines that no other rule would take: only the block hides them.
/// Each has a digit or mixed case, as base64 does; a run of letters like a
/// word is left readable for other writers.
fn body() -> [String; 3] {
    ["q7".repeat(6), "Zz".repeat(20), ["Ab", "1="].concat()]
}

const FAILED: &str = "worker.service: Failed with result 'exit-code'.";

#[test]
fn another_writers_lines_stay_and_a_split_key_stays_hidden() {
    let mut s = Scrubber::new();
    assert_eq!(s.scrub_stream("a", &marker("BEGIN")).text, "<private-key>");
    for line in body() {
        assert_eq!(s.scrub_stream("b", FAILED).text, FAILED);
        assert_eq!(s.scrub_stream("a", &line).text, "<private-key>", "{line}");
        // a field of the line neither sees nor ends the block
        assert_eq!(s.scrub_field("a", "bash").text, "bash");
    }
    assert_eq!(s.scrub_stream("a", &marker("END")).text, "<private-key>");
    assert_eq!(s.scrub_stream("a", "restarted").text, "restarted");
}

#[test]
fn ordinary_lines_are_kept_and_end_the_block() {
    let mut s = Scrubber::new();
    s.scrub(&marker("BEGIN"));
    // one ordinary line does not end it: the body is still hidden after it
    assert_eq!(s.clean(FAILED), FAILED);
    assert_eq!(s.clean(&body()[0]), "<private-key>");
    for _ in 0..MAX_PEM_GAP {
        assert!(s.in_private_key());
        assert_eq!(s.clean(FAILED), FAILED);
    }
    assert!(!s.in_private_key());
    assert_eq!(s.clean("restarted"), "restarted");
}

#[test]
fn address_numbers_are_shared_by_writers() {
    let mut s = Scrubber::new();
    assert_eq!(s.scrub_stream("a", "from 192.0.2.1").text, "from <ip4:1>");
    assert_eq!(s.scrub_stream("b", "from 192.0.2.2").text, "from <ip4:2>");
    assert_eq!(s.scrub_stream("b", "from 192.0.2.1").text, "from <ip4:1>");
}

#[test]
fn a_forgotten_writer_does_not_leak_the_rest_of_its_key() {
    let mut s = Scrubber::new();
    for i in 0..=MAX_STREAMS {
        s.scrub_stream(&format!("unit-{i}"), &marker("BEGIN"));
    }
    // unit-0 was heard longest ago and has been forgotten.
    for line in body() {
        assert_eq!(
            s.scrub_stream("unit-0", &line).text,
            "<private-key>",
            "{line}"
        );
    }
    assert_eq!(s.scrub_stream("unit-0", FAILED).text, FAILED);
}

/// Lines a detector reads; a key block elsewhere must not hide them.
const DETECTOR_LINES: [&str; 3] = [
    "Failed password for root from 192.0.2.1 port 22 ssh2",
    "Accepted publickey for root from 192.0.2.1 port 22 ssh2: ED25519 SHA256:Zx9yW8vU7tS6rQ5pO4nM3lK2jI1hG0fEdCbAq7Rw3Tk",
    "example.service: Main process exited, code=exited, status=1/FAILURE",
];

/// The line as a scrubber with nothing open writes it.
fn detector_reads(s: &mut Scrubber, writer: &str, line: &str) {
    let out = s.scrub_stream(writer, line).text;
    assert_eq!(out, clean(line), "{writer}: {line}");
}

#[test]
fn after_an_eviction_other_lines_stay_readable() {
    let mut s = Scrubber::new();
    for i in 0..=MAX_STREAMS {
        s.scrub_stream(&format!("unit-{i}"), &marker("BEGIN"));
    }
    // at once, from writers with no state
    for (i, line) in DETECTOR_LINES.iter().enumerate() {
        detector_reads(&mut s, &format!("new-{i}"), line);
    }
    // the rest of the evicted key stays hidden
    for line in body() {
        assert_eq!(
            s.scrub_stream("unit-0", &line).text,
            "<private-key>",
            "{line}"
        );
    }
    // and still after a long while, for one writer line after line
    for _ in 0..1000 {
        for line in DETECTOR_LINES {
            detector_reads(&mut s, "sshd", line);
        }
    }
}

#[test]
fn a_silent_writers_open_block_expires() {
    let mut s = Scrubber::new();
    s.scrub_stream("quiet", &marker("BEGIN"));
    for _ in 0..5000 {
        s.scrub_stream("busy", "request served");
    }
    // nothing is open any more: a bare token reads again
    assert_eq!(s.scrub_stream("other", "Restart2").text, "Restart2");
}

#[test]
fn the_fallback_after_an_eviction_expires() {
    let mut s = Scrubber::new();
    for i in 0..=MAX_STREAMS {
        s.scrub_stream(&format!("unit-{i}"), &marker("BEGIN"));
    }
    for _ in 0..10_000 {
        s.scrub_stream("busy", "request served");
    }
    assert_eq!(s.scrub_stream("other", "Restart2").text, "Restart2");
}

#[test]
fn a_key_that_changes_writer_stays_hidden() {
    let mut s = Scrubber::new();
    s.scrub_stream("example.service\0", &marker("BEGIN"));
    for line in body() {
        assert_eq!(
            s.scrub_stream("example", &line).text,
            "<private-key>",
            "{line}"
        );
    }
    detector_reads(&mut s, "example", DETECTOR_LINES[0]);
    s.scrub_stream("example.service\0", &marker("END"));
    assert_eq!(s.scrub_stream("example", "restarted").text, "restarted");
}

/// Twelve characters and more, so that copies are looked for.
const LONG_A: &str = "Qm7xVb2nKd9w";

#[test]
fn copies_of_a_password_go_too() {
    // No cue word in front of the copy and text after it, so that only the
    // rule for copies can take it.
    for tail in [",", ";", "&", "}", "\"", ",\"", ".)", ",Lp2z", ";Lp2z"] {
        for key in ["password", "db_pass"] {
            let line = format!("{key}={LONG_A}{tail} got {LONG_A} from them");
            let out = clean(&line);
            assert!(
                !out.contains(LONG_A) && !out.contains("Lp2z"),
                "{line} -> {out}"
            );
            // the copy with its punctuation
            let line = format!("{key}={LONG_A}{tail} got {LONG_A}{tail} from them");
            let out = clean(&line);
            assert!(
                !out.contains(LONG_A) && !out.contains("Lp2z"),
                "{line} -> {out}"
            );
        }
    }
    // one that opens with punctuation
    let line = format!("password=;{LONG_A}, got {LONG_A} from them");
    let out = clean(&line);
    assert!(!out.contains(LONG_A), "{line} -> {out}");
}

#[test]
fn a_pair_inside_a_value_still_hides_what_follows_it() {
    for line in [
        format!("password={A},token: {LONG_A} end"),
        format!("password={A},secret {LONG_A} end"),
        format!("db_pass: token {LONG_A} end"),
        format!("psk: password {LONG_A} end"),
    ] {
        let out = clean(&line);
        assert!(!out.contains(LONG_A), "{line} -> {out}");
    }
}

#[test]
fn connection_strings_keep_the_next_pair() {
    let v = [A, B].concat();
    assert_eq!(
        clean(&format!("Server=db;Password={v};Database=app")),
        "Server=db;Password=<secret>;Database=app"
    );
    assert_eq!(
        clean(&format!("Password={v};Server=db;User Id=sa")),
        "Password=<secret>;Server=db;User Id=sa"
    );
    // no `name=` after the `;`: it is all password
    gone(&format!("Password={A};{B}"));
    gone(&format!("Password={A};{B};Database=app"));
    gone(&format!("Password={A};{B}=="));
    // The limit: a password that holds `;word=x` reads as two pairs, and
    // `word=x` stays.
    assert_eq!(
        clean(&format!("Password={A};word={B}")),
        format!("Password=<secret>;word={B}")
    );
    assert_eq!(clean("pass=12,fail=0"), "pass=12,fail=0");
    assert_eq!(clean("pass=12,fail=0,skip=1"), "pass=12,fail=0,skip=1");
}

/// A key as a wrapping log writes it: `front(i)` before each line.
fn logged(front: impl Fn(usize) -> String) -> Vec<String> {
    let mut lines = vec![
        marker("BEGIN"),
        ["Proc-", "Type: 4,ENCRYPTED"].concat(),
        String::new(),
        ["Qm7xLp2z"; 8].concat(),
        ["Zz9Kv3Tn"; 8].concat(),
        ["Wx4R", "b8=="].concat(),
        marker("END"),
    ];
    for (i, line) in lines.iter_mut().enumerate() {
        *line = format!("{}{line}", front(i)).trim_end().to_string();
    }
    lines
}

#[test]
fn a_key_logged_with_text_in_front_is_hidden() {
    let fronts: [fn(usize) -> String; 4] = [
        |_| "key: ".to_string(),
        |_| "tool wrote line ".to_string(),
        |i| format!("12:00:{i:02} app[{}]: ", 700 + i),
        |_| "key=".to_string(),
    ];
    for front in fronts {
        let mut s = Scrubber::new();
        for (i, line) in logged(front).iter().enumerate() {
            let out = s.scrub_stream("app", line).text;
            for part in ["Qm7x", "Zz9K", "Wx4R", "b8==", "ENCRYPTED"] {
                assert!(!out.contains(part), "{line} -> {out}");
            }
            // an ordinary line of the same writer in between
            if i < 6 {
                assert_eq!(s.scrub_stream("app", FAILED).text, FAILED, "{line}");
                // odd tokens go, what a detector reads stays
                let out = s.scrub_stream("app", DETECTOR_LINES[i % 3]).text;
                let read = [
                    "Failed password for root from <ip4:1> port 22",
                    "Accepted publickey for root from <ip4:1> port 22",
                    "example.service: Main process exited, code=exited, status=",
                ];
                assert!(out.starts_with(read[i % 3]), "{out}");
            }
        }
        assert_eq!(s.scrub_stream("app", "restarted now").text, "restarted now");
    }
}

#[test]
fn words_of_other_writers_stay_and_tokens_go() {
    let mut s = Scrubber::new();
    s.scrub_stream("app", &marker("BEGIN"));
    for word in ["restarted", "Done", "ok", "connected"] {
        assert_eq!(s.scrub_stream("other", word).text, word);
    }
    for token in ["Restart2", "doNe", "DONE", "Ab1=", "abc+def", "q7q7"] {
        assert_eq!(
            s.scrub_stream("other", token).text,
            "<private-key>",
            "{token}"
        );
    }
    let long = "q".repeat(40);
    assert_eq!(s.scrub_stream("other", &long).text, "<private-key>");
}

#[test]
fn a_blank_key_line_in_a_wrapping_log_is_hidden() {
    let wrap = |line: &str| ["{\"log\":\"", line, "\"}"].concat();
    let mut s = Scrubber::new();
    s.scrub_stream("app", &wrap(&marker("BEGIN")));
    assert_eq!(s.scrub_stream("app", &wrap("")).text, "<private-key>");
    assert_eq!(s.scrub_stream("app", &wrap("Ab1=")).text, "<private-key>");
}

#[test]
fn a_word_of_another_writer_stays_up_to_fifteen_letters() {
    let mut s = Scrubber::new();
    s.scrub_stream("app", &marker("BEGIN"));
    let word = "q".repeat(15);
    assert_eq!(s.scrub_stream("other", &word).text, word);
    let longer = "q".repeat(16);
    assert_eq!(s.scrub_stream("other", &longer).text, "<private-key>");
}

/// Logs whose front differs between the BEGIN line and the body: a word
/// more on the BEGIN line, text after the body, a changing glued front.
const UNMATCHED: [fn(usize, &str) -> String; 3] = [
    |i, line| {
        let key = if i == 0 { " key:" } else { "" };
        format!("Dec 22 10:00:{i:02}{key} {line}")
    },
    |_, line| format!("{{\"log\":\"{line}\\n\",\"stream\":\"stderr\"}}"),
    |i, line| format!("{{\"ts\":{},\"msg\":\"{line}\"}}", 171_201 + i),
];

#[test]
fn a_key_behind_an_unmatched_front_is_hidden() {
    let long = ["Qm7xLp2z"; 8].concat();
    let short = ["b8Qx", "7w=="].concat();
    for wrap in UNMATCHED {
        // the short line alone, and after more long lines than end a block
        for longs in [0, 1, usize::from(MAX_PEM_GAP) + 4] {
            let mut s = Scrubber::new();
            s.scrub_stream("app", &wrap(0, &marker("BEGIN")));
            let mut body = vec![&long; longs];
            body.push(&short);
            for (i, line) in body.into_iter().enumerate() {
                let line = wrap(i + 1, line);
                let out = s.scrub_stream("app", &line).text;
                for part in ["Qm7x", "Lp2z", "b8Qx", "7w=="] {
                    assert!(!out.contains(part), "{line} -> {out}");
                }
            }
        }
    }
}

#[test]
fn a_failed_login_in_the_writers_own_block_still_reads() {
    let mut s = Scrubber::new();
    s.scrub_stream("app", &marker("BEGIN"));
    assert_eq!(
        s.scrub_stream("app", DETECTOR_LINES[0]).text,
        "Failed password for root from <ip4:1> port 22 <private-key>"
    );
}
