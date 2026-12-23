// Temporary: old against new over generated lines.
#[path = "tmp_old/compare.rs"]
mod compare;
#[allow(warnings, clippy::all)]
#[path = "tmp_old/scrub_old.rs"]
mod old;

#[test]
fn generated_lines() {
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
