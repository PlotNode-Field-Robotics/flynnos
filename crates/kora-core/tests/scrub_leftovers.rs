//! What the login rewrite (#1014) left (FT-1869). Synthetic data only.

use std::time::{Duration, Instant};

use kora_core::scrub::{Scrubber, cut_password_values};

fn clean(line: &str) -> String {
    Scrubber::new().clean(line)
}

fn gone(line: &str, part: &str) {
    let out = clean(line);
    assert!(!out.contains(part), "{line} -> {out}");
}

/// 1. A separator inside a quoted argument ends no login.
#[test]
fn a_quoted_separator_and_command_end_no_login() {
    for line in [
        r#"curl -H "x | sort" -u admin:qzv h"#,
        r#"curl -H 'x; docker run' -u admin:qzv h"#,
        r#"curl -H "x && sudo" -u admin:qzv h"#,
        r#"curl -H "x;sort" -u admin:qzv h"#,
        r#"curl -H "a \" | sort" -u admin:qzv h"#,
        r#"curl -H '$(sort' -u admin:qzv h"#,
        r#"curl -H "a curl | sort" -u admin:qzv h"#,
        r#"can't reach: curl -H "x | sort" -u admin:qzv h"#,
        r#"sh -c 'curl -H "x | sort" -u admin:qzv h'"#,
        r#"{\"cmd\":\"curl -H \\\"x | sort\\\" -u admin:qzv h\"}"#,
    ] {
        gone(line, "qzv");
        let out = cut_password_values(line);
        assert!(!out.contains("qzv"), "{line} -> {out}");
    }
}

/// 2. A password's symbol in front of `@host` takes the whole token.
#[test]
fn a_short_token_before_a_host_keeps_no_front() {
    for tok in [
        ["Summer2024", "!pass"].concat(),
        ["Summer2024", "!"].concat(),
        ["qzv", "$wrd"].concat(),
        ["Qzv", "#x9"].concat(),
    ] {
        let out = clean(&format!("login {tok}@host.example ok"));
        assert_eq!(out, "login <secret>@host.example ok", "{tok}");
    }
}

/// 3. A login goes on over a continued line, in one text or call by call.
#[test]
fn a_login_goes_on_over_a_continued_line() {
    gone("curl https://h.example \\\n  -u admin:qzv", "qzv");
    gone("docker login \\\n  -u admin:qzv", "qzv");
    let mut s = Scrubber::new();
    s.scrub_stream("a", "curl -s https://h.example \\");
    s.scrub_stream("b", "something else");
    s.scrub_stream("a", "  -H 'X-A: 1' \\");
    let out = s.scrub_stream("a", "  -u admin:qzv").text;
    assert_eq!(out, "  -u admin:<secret>");
    // The line after the last one is on its own.
    let line = "docker run -u app:grp img";
    assert_eq!(s.scrub_stream("a", line).text, line);
}

/// 4. and 5. Another command after the login's keeps its user and group.
#[test]
fn another_command_after_a_login_stays() {
    for line in [
        "curl h; timeout 5 docker run -u app:grp img",
        "curl h; then docker run -u app:grp img",
        "curl h; FOO=1 sudo -u app:grp ls",
        "curl h ;docker run -u app:grp img",
        "curl h;docker run -u app:grp img",
        "curl h&&sudo -u app:grp ls",
        "curl h && env A=b nice -n 10 docker run -u app:grp img",
        "curl h && git push -u origin:main",
        r#"msg="curl h"; docker run -u app:grp img"#,
        r#"wget -q -U "agent:x" h"#,
        r#"curl h; wget -U "agent:x" h"#,
    ] {
        assert_eq!(clean(line), line);
    }
    gone("curl -U proxy:qzv h", "qzv");
    gone("wget h; curl -U proxy:qzv h", "qzv");
    gone("wget --user=admin:qzv h", "qzv");
}

/// 6. What stands in front of a password key in front of `@host` is judged.
#[test]
fn a_random_front_of_a_password_key_goes() {
    let head = ["zq7vk2mt", "!4xpwgcXk"].concat();
    let line = format!("{head};pw=abc@x.de");
    let out = clean(&line);
    assert!(
        !out.contains("zq7vk") && !out.contains("4xpw") && !out.contains("abc"),
        "{line} -> {out}"
    );
    assert!(clean("db=1;pw=abc@x.de").starts_with("db=1;pw="));
}

/// 7. A password key is no user in front of a host.
#[test]
fn a_password_key_and_value_before_a_host_take_the_path() {
    let pw = ["Qzv", "7wrbn"].concat();
    for key in ["pw", "pass", "db_password"] {
        let line = format!("x {key}:{pw}@host.example/TailPart ok");
        let out = clean(&line);
        assert_eq!(out, format!("x {key}:<secret> ok"), "{line}");
    }
}

/// Long hostile lines stay quick: the time grows with the length.
#[test]
fn very_long_hostile_lines_are_scrubbed_quickly() {
    let started = Instant::now();
    for piece in [
        "curl \" ; | && ;docker $( ' \\\" wget then FOO=1 -u a:b ",
        ";sort|su&&ps",
        "a!;pw=x@y.de;",
        "pw:abcdefg@x.de/",
        "curl \\\n",
    ] {
        let line = format!("curl {}", piece.repeat(200_000 / piece.len()));
        let mut s = Scrubber::new();
        s.scrub(&line);
        cut_password_values(&line);
    }
    assert!(started.elapsed() < Duration::from_secs(60));
}
