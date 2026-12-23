// Temporary: old against new over generated lines.
#[path = "tmp_old/compare.rs"]
mod compare;
#[allow(warnings, clippy::all)]
#[path = "tmp_old/scrub_old.rs"]
mod old;

#[allow(warnings, clippy::all)]
#[path = "tmp_old/scrub_e4.rs"]
mod e4;

/// The corrected copy and inner-pair tests against the head under review.
fn prove_on_e4() {
    let long = "Qm7xVb2nKd9w";
    let mut lines = Vec::new();
    for tail in [",", ";", "&", "}", "\"", ",\"", ".)", ",Lp2z", ";Lp2z"] {
        for key in ["password", "db_pass"] {
            lines.push(format!("{key}={long}{tail} got {long} from them"));
            lines.push(format!("{key}={long}{tail} got {long}{tail} from them"));
        }
    }
    lines.push(format!("password=;{long}, got {long} from them"));
    lines.push(format!("password=Qm7x,token: {long} end"));
    lines.push(format!("password=Qm7x,secret {long} end"));
    lines.push(format!("db_pass: token {long} end"));
    lines.push(format!("psk: password {long} end"));
    for line in &lines {
        let out = e4::Scrubber::new().clean(line);
        if out.contains(long) || out.contains("Lp2z") {
            println!("E4LEAK\t{line:?}\t{out:?}");
        }
    }
    println!("E4 checked {}", lines.len());
}

#[test]
fn generated_lines() {
    prove_on_e4();
    let parts = [
        "password=",
        "db_pass=",
        "pass: ",
        "pass=",
        "psk=",
        "pw ",
        "passcode: ",
        "secret=",
        "secret ",
        "token ",
        "token: ",
        "session_token=",
        "with password ",
        "api key ",
        "Cookie: ",
        "Set-Cookie: ",
        "cookie=",
        "sid=",
        "--pass ",
        "--password ",
        "--psk ",
        "Bearer ",
        "Authorization: ",
        "credentials: ",
        "mysql -p",
        "password",
        "x",
        "user",
        ",",
        ";",
        "&",
        "}",
        "{",
        "[",
        "]",
        "(",
        ")",
        " ",
        " ",
        " ",
        "\"",
        "'",
        ":",
        "=",
        "?",
        "\\\"",
        "://u:",
        "@h.example",
        "Zq7vK2mT4xPw9R",
        "hunter22xyz",
        "Qm7xVb2nKd9w",
        "Lp2z",
        "12",
        "ok",
        "Database=app",
        "%3D",
        "192.0.2.1",
        "a@b.example",
    ];
    let mut x: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = move |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % n as u64) as usize
    };
    let (mut before, mut after) = (Vec::new(), Vec::new());
    for _ in 0..100_000 {
        let line: String = (0..2 + next(9)).map(|_| parts[next(parts.len())]).collect();
        let was = old::Scrubber::new().clean(&line);
        let now = kora_core::scrub::Scrubber::new().clean(&line);
        before.push(was.clone());
        after.push(now.clone());
        // every line that differs in what it shows; the rest only counted
        if was != now {
            compare::compare(&line, &was, &now, false);
        }
    }
    let moved = before.iter().zip(&after).filter(|(a, b)| a != b).count();
    println!("TOTAL moved {moved}");
    panic!("temporary: print the comparison");
}
