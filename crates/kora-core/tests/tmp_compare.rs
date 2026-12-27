#![allow(dead_code, clippy::all)]
// TEMPORARY: compares the output of main's scrubber with the branch's.
use std::cell::RefCell;
thread_local!(static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) });
mod new {

    use kora_core::scrub::{ScrubConfig, Scrubber, entropy, looks_secret};

    // ------------------------------------------------------------------ helpers

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    const HEXL: &[u8] = b"0123456789abcdef";
    const HEXU: &[u8] = b"0123456789ABCDEF";
    const HEXM: &[u8] = b"0123456789abcdefABCDEF";
    const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    const B64U: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    const LOWER: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
    const UPNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    const DIGITS: &[u8] = b"0123456789";
    const LOWNUM: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";

    const ALPHABETS: &[&[u8]] = &[
        HEXL, HEXU, HEXM, B64, B64U, ALNUM, LOWER, UPNUM, DIGITS, LOWNUM,
    ];

    const WORDS: &[&str] = &[
        "config",
        "service",
        "handler",
        "loader",
        "factory",
        "request",
        "session",
        "storage",
        "manager",
        "buffer",
        "kernel",
        "device",
        "driver",
        "network",
        "monitor",
        "backup",
        "Task",
        "Data",
        "Example",
        "Temperature",
        "Celsius",
        "deployment",
        "worker",
        "queue",
        "cache",
    ];

    fn token(rng: &mut Rng, alpha: &[u8], len: usize) -> String {
        (0..len)
            .map(|_| char::from(alpha[rng.below(alpha.len())]))
            .collect()
    }

    /// A name made of words: camel, snake, kebab or run together, with a digit
    /// tail now and then, cut to `len` characters when it is longer.
    fn wordy(rng: &mut Rng, len: usize) -> String {
        let style = rng.below(4);
        let mut out = String::new();
        while out.len() < len {
            let w = WORDS[rng.below(WORDS.len())];
            match style {
                0 => out.push_str(w),
                1 => {
                    if !out.is_empty() {
                        out.push('_');
                    }
                    out.push_str(&w.to_ascii_lowercase());
                }
                2 => {
                    if !out.is_empty() {
                        out.push('-');
                    }
                    out.push_str(&w.to_ascii_lowercase());
                }
                _ => out.push_str(&w.to_ascii_lowercase()),
            }
            if rng.below(3) == 0 {
                out.push_str(&rng.below(100).to_string());
            }
        }
        out.truncate(len);
        out
    }

    fn fnv(h: &mut u64, s: &str) {
        crate::OUT.with(|o| o.borrow_mut().push(s.to_string()));
        for b in s.bytes() {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(0x0000_0100_0000_01B3);
        }
    }

    /// Scrub `lines` with one scrubber and fold every output and its counts
    /// into `h`.
    fn run(h: &mut u64, lines: &[String]) -> Vec<String> {
        let mut s = Scrubber::new();
        let mut outs = Vec::new();
        for l in lines {
            let r = s.scrub(l);
            fnv(h, &r.text);
            fnv(
                h,
                &format!("{:?}|{}\n", r.redactions.counts, r.truncated_bytes),
            );
            outs.push(r.text);
        }
        outs
    }

    fn one(h: &mut u64, line: &str) -> String {
        run(h, &[line.to_string()]).remove(0)
    }

    fn b64_encode(data: &[u8], url: bool, pad: bool) -> String {
        let tab: &[u8] = if url { B64U } else { B64 };
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let n = chunk.len();
            let v = (u32::from(chunk[0]) << 16)
                | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
                | u32::from(*chunk.get(2).unwrap_or(&0));
            for i in 0..=n {
                out.push(char::from(tab[((v >> (18 - 6 * i)) & 63) as usize]));
            }
            if pad {
                for _ in n..3 {
                    out.push('=');
                }
            }
        }
        out
    }

    fn hex_encode(data: &[u8]) -> String {
        data.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn pct_encode(s: &str) -> String {
        s.bytes().map(|b| format!("%{b:02X}")).collect()
    }

    fn pct_encode_some(s: &str) -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_string()
                } else {
                    format!("%{:02X}", c as u32)
                }
            })
            .collect()
    }

    fn u_escape(s: &str) -> String {
        s.chars().map(|c| format!("\\u{:04x}", c as u32)).collect()
    }

    fn fullwidth(s: &str) -> String {
        s.chars()
            .map(|c| {
                if ('!'..='~').contains(&c) {
                    char::from_u32(c as u32 + 0xFEE0).unwrap_or(c)
                } else {
                    c
                }
            })
            .collect()
    }

    // ------------------------------------------------------------- explicit tests

    fn clean(line: &str) -> String {
        Scrubber::new().clean(line)
    }

    fn counts_total_and_secret_kinds_are_exact() {
        let mut s = Scrubber::new();
        let r = s.scrub("password=Zq7vK2mT4xP and host 192.0.2.5 and 192.0.2.6");
        assert_eq!(r.redactions.counts.get("key_value"), Some(&1));
        assert_eq!(r.redactions.counts.get("ipv4"), Some(&2));
        assert_eq!(r.redactions.total(), 3);
        assert!(r.redactions.any_secret());
        // Addresses alone are privacy rules, not secrets.
        let r = s.scrub("host 192.0.2.5 and fe80::1:2 and aa:bb:cc:dd:ee:ff");
        assert!(r.redactions.total() >= 3);
        assert!(!r.redactions.any_secret(), "{:?}", r.redactions);
        // Nothing removed.
        let r = s.scrub("all quiet on the western front");
        assert_eq!(r.redactions.total(), 0);
        assert!(!r.redactions.any_secret());
    }

    fn an_address_hiding_in_an_encoding_does_not_make_it_a_secret_run() {
        // Percent-encoded dots: the decoded form has only an address, which is
        // not something to hide, so the line stays as written.
        let line = "peer 192%2E0%2E2%2E55 up";
        assert_eq!(clean(line), line);
    }

    fn every_counter_counts_each_removal_once() {
        let cases: &[(&str, &str, u32)] = &[
            (
                "ansi \u{1b}[31mred\u{1b}[0m and \u{1b}[1mbold\u{1b}[0m",
                "escape",
                4,
            ),
            (
                "https://u1:p4ssw0rd@db.example/x https://u2:q7ssw0rd@db.example/y",
                "url_credentials",
                2,
            ),
            (
                "user:p4ssw0rd1@host.example.org and bob:q7ssw0rd2@host.example.org",
                "url_credentials",
                2,
            ),
            (
                "a=eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.c2lnbmF0dXJlMTIzNDU2 b=eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiI1Njc4In0.c2lnbmF0dXJlNjU0MzIx",
                "jwt",
                2,
            ),
            (
                "t1 ghp_Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5AoXiV1 t2 ghp_Aq7vK2mT4xPw9RbN3cYdLs8HfJgUe5AoXiV1",
                "github",
                2,
            ),
            ("AKIAZQ7VK2MT4XPW9RBN and AKIAAQ7VK2MT4XPW9RBN", "aws", 2),
            (
                "xoxb-1234567890-abcdefghijkl-ZQ7vK2mT4xPw9RbN3cYd and xoxb-1234567891-abcdefghijkl-ZQ7vK2mT4xPw9RbN3cYe",
                "slack",
                2,
            ),
            (
                "sk-Zq7vK2mT4xPw9RbN3cYdLs8H and sk-Aq7vK2mT4xPw9RbN3cYdLs8H",
                "api_key",
                2,
            ),
            (
                "Authorization: Bearer Zq7vK2mT4xPw9RbN3cYd; Proxy-Authorization: Basic Aq7vK2mT4xPw9RbN3cYd",
                "auth_header",
                2,
            ),
            ("password=hunter22xyz token=Zq7vK2mT4xPw", "key_value", 2),
            ("mail a@example.org and b@example.org", "email", 2),
            ("in /home/alice/x and /Users/bob/y", "home_path", 2),
            ("a 192.0.2.5 b 192.0.2.6 c 192.0.2.5", "ipv4", 3),
            ("a 2001:db8::1 b 2001:db8::2", "ipv6", 2),
            ("a aa:bb:cc:dd:ee:ff b 11:22:33:44:55:66", "mac", 2),
            (
                "a Zq7vK2mT4xPw9RbN3cYdLs8H b Aq7vK2mT4xPw9RbN3cYdLs8H",
                "high_entropy",
                2,
            ),
        ];
        for (line, kind, want) in cases {
            let r = Scrubber::new().scrub(line);
            assert_eq!(
                r.redactions.counts.get(kind),
                Some(want),
                "{kind}: {line} -> {} {:?}",
                r.text,
                r.redactions.counts
            );
        }
    }

    fn the_cap_cuts_and_says_how_much() {
        let mut s = Scrubber::with_config(ScrubConfig {
            max_bytes: 10,
            ..ScrubConfig::default()
        });
        // A cut at a blank: nothing masked, 9 bytes dropped.
        let r = s.scrub("0123456789 abcdefgh");
        assert_eq!(r.text, "0123456789 [truncated 9 bytes]");
        assert_eq!(r.truncated_bytes, 9);
        // A cut inside a token of 5 or more bytes: that token is masked.
        let r = s.scrub("xx 1234567890abcdef");
        assert_eq!(r.text, "xx <secret> [truncated 9 bytes]");
        // A cut inside a short token (4 bytes) stays.
        let r = s.scrub("xxxxxx 12345678");
        assert_eq!(r.text, "xxxxxx 123 [truncated 5 bytes]");
        // The byte before the cut is a blank: the next token is whole.
        let r = s.scrub("xxxxxxxxx abcdef");
        assert_eq!(r.text, "xxxxxxxxx  [truncated 6 bytes]");
        // The byte after the cut is a blank: the token ends there.
        let r = s.scrub("xxxxxxxxxx abcdef");
        assert_eq!(r.text, "xxxxxxxxxx [truncated 7 bytes]");
        // A cut one byte earlier than the blank: the token is cut at its end.
        let r = s.scrub("xxxxxxxxx yyyyyyy");
        assert_eq!(r.truncated_bytes, 7);
        // Under the cap: untouched, nothing cut.
        let r = s.scrub("short");
        assert_eq!(r.text, "short");
        assert_eq!(r.truncated_bytes, 0);
        // A cap of zero cuts everything and does not panic.
        let mut z = Scrubber::with_config(ScrubConfig {
            max_bytes: 0,
            ..ScrubConfig::default()
        });
        let r = z.scrub("abc def");
        assert_eq!(r.text, " [truncated 7 bytes]");
        assert_eq!(r.truncated_bytes, 7);
        // Exactly the cap: no cut.
        let r = s.scrub("0123456789");
        assert_eq!(r.text, "0123456789");
        assert_eq!(r.truncated_bytes, 0);
    }

    fn a_private_key_block_stays_open_for_512_lines() {
        let mut s = Scrubber::new();
        s.scrub("-----BEGIN PRIVATE KEY-----");
        assert!(s.in_private_key());
        for i in 1..=511 {
            let r = s.scrub("MIIBVQIBADANBgkqhkiG9w0BAQEFAASCAT8wggE7AgEAAkEA");
            assert_eq!(r.text, "<private-key>", "body line {i}");
            assert!(s.in_private_key(), "open after body line {i}");
        }
        // The 512th body line is still inside; after it the block is lost.
        let r = s.scrub("MIIBVQIBADANBgkqhkiG9w0BAQEFAASCAT8wggE7AgEAAkEA");
        assert_eq!(r.text, "<private-key>");
        assert!(!s.in_private_key());
        assert_eq!(s.clean("hello world"), "hello world");
    }

    fn every_look_alike_letter_folds_to_its_ascii_letter() {
        // (look-alike, the letter it stands for), one per arm of the fold.
        let table: &[(char, char)] = &[
            ('\u{0430}', 'a'),
            ('\u{0441}', 'c'),
            ('\u{0501}', 'd'),
            ('\u{0435}', 'e'),
            ('\u{04BB}', 'h'),
            ('\u{0456}', 'i'),
            ('\u{03B9}', 'i'),
            ('\u{0458}', 'j'),
            ('\u{04CF}', 'l'),
            ('\u{043E}', 'o'),
            ('\u{03BF}', 'o'),
            ('\u{0440}', 'p'),
            ('\u{051B}', 'q'),
            ('\u{0455}', 's'),
            ('\u{03BD}', 'v'),
            ('\u{051D}', 'w'),
            ('\u{0445}', 'x'),
            ('\u{0443}', 'y'),
            ('\u{0410}', 'A'),
            ('\u{0391}', 'A'),
            ('\u{0412}', 'B'),
            ('\u{0392}', 'B'),
            ('\u{0421}', 'C'),
            ('\u{0415}', 'E'),
            ('\u{0395}', 'E'),
            ('\u{041D}', 'H'),
            ('\u{0397}', 'H'),
            ('\u{0406}', 'I'),
            ('\u{0399}', 'I'),
            ('\u{0408}', 'J'),
            ('\u{041A}', 'K'),
            ('\u{039A}', 'K'),
            ('\u{041C}', 'M'),
            ('\u{039C}', 'M'),
            ('\u{039D}', 'N'),
            ('\u{041E}', 'O'),
            ('\u{039F}', 'O'),
            ('\u{0420}', 'P'),
            ('\u{03A1}', 'P'),
            ('\u{0405}', 'S'),
            ('\u{0422}', 'T'),
            ('\u{03A4}', 'T'),
            ('\u{0425}', 'X'),
            ('\u{03A7}', 'X'),
            ('\u{0423}', 'Y'),
            ('\u{03A5}', 'Y'),
            ('\u{0396}', 'Z'),
        ];
        for (look, ascii) in table {
            // A GitHub token with the look-alike in its body: only after the
            // fold is it 36 letters and digits.
            let body = "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8";
            let line = format!("tok ghp_{}{look}{} end", &body[..20], &body[21..]);
            let out = clean(&line);
            assert!(
                out.contains("<github-token>"),
                "{look:?} for {ascii}: {out}"
            );
            assert!(out.is_ascii(), "{look:?}: {out}");
            assert!(!out.contains("A1b2C3d4"), "{look:?}: {out}");
            // The folded letter is the one that was meant: the body decodes to
            // the same token as with the plain letter.
            let plain = format!("tok ghp_{}{ascii}{} end", &body[..20], &body[21..]);
            assert_eq!(out, clean(&plain), "{look:?} for {ascii}");
        }
        // Zero-width characters and the soft hyphen are dropped, full-width
        // letters become ASCII.
        for z in [
            '\u{200B}', '\u{200C}', '\u{200D}', '\u{2060}', '\u{FEFF}', '\u{00AD}',
        ] {
            let line = format!(
                "tok ghp_{}{z}{} end",
                &"A1b2C3d4E5f6G7h8I9j0"[..10],
                "K1l2M3n4O5p6Q7r8S9t0U1v2W3x4"
            );
            let out = clean(&line);
            assert!(out.contains("<github-token>"), "{z:?}: {out}");
        }
        let out = clean(&format!(
            "tok {} end",
            fullwidth("ghp_A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8")
        ));
        assert!(out.contains("<github-token>"), "{out}");
    }

    // ------------------------------------------------------------------- corpus

    const CONTEXTS: &[(&str, &str)] = &[
        ("", ""),
        ("value ", " end"),
        ("x=", ""),
        ("token=", " ok"),
        ("password: ", ""),
        ("user:", "@host.example"),
        ("https://", "@host.example/"),
        ("https://host.example/", ""),
        ("/var/lib/", "/x"),
        ("sha256:", ""),
        ("SHA256:", " ok"),
        ("Authorization: Bearer ", ""),
        ("-p", ""),
        ("é", ""),
        ("日本", "日本"),
        ("\\n", ""),
        ("k=\"", "\""),
        ("commit ", ""),
        ("request_id=", ""),
        ("peer ", ""),
        ("item_id=", " done"),
        ("secret ", " done"),
        (" ", " "),
        ("a/", "/b"),
        ("md5:", ""),
        ("mysql -p", " db"),
        ("--password ", ""),
        ("api key: ", "."),
    ];

    const URL_CONTEXTS: &[(&str, &str)] = &[
        ("redis://", ""),
        ("https://", "@host.example"),
        ("https://", "/path"),
        ("https://", ":8443/x"),
        ("postgres://app:", "@db.example/x"),
        ("ftp://:", "@files.example"),
    ];

    fn sweep(h: &mut u64) {
        let mut rng = Rng(0x00C0_FFEE);
        for alpha in ALPHABETS {
            for len in 1..=72usize {
                for round in 0..2usize {
                    let tok = token(&mut rng, alpha, len);
                    let pick = (len * 7 + round * 13 + alpha[0] as usize) % CONTEXTS.len();
                    for k in 0..3 {
                        let (pre, post) = CONTEXTS[(pick + k * 9) % CONTEXTS.len()];
                        one(h, &format!("{pre}{tok}{post}"));
                    }
                    for pad in ["=", "=="] {
                        one(h, &format!("val {tok}{pad} end"));
                    }
                }
            }
        }
        for len in 1..=72usize {
            for round in 0..2usize {
                let tok = wordy(&mut rng, len);
                for k in 0..4 {
                    let (pre, post) = CONTEXTS[(len * 3 + round + k * 7) % CONTEXTS.len()];
                    one(h, &format!("{pre}{tok}{post}"));
                }
                one(h, &format!("/usr/lib/{tok}/{tok}"));
                one(h, &format!("{tok}-{tok}-{round}x"));
            }
        }
    }

    fn urls(h: &mut u64) {
        let mut rng = Rng(0x00BA_DCAB);
        for alpha in [B64, B64U, HEXL, ALNUM, LOWNUM, HEXM] {
            for len in 1..=72usize {
                let tok = token(&mut rng, alpha, len);
                for (pre, post) in URL_CONTEXTS {
                    one(h, &format!("{pre}{tok}{post}"));
                }
                one(h, &format!("see https://host.example/a/{tok}/b?x=1"));
                one(h, &format!("{tok}:{tok}@host.example.org"));
                one(h, &format!("scp {tok}@host.example:/srv"));
            }
        }
        let mut rng = Rng(0x00D0_0D1E);
        for len in 1..=60usize {
            let w = wordy(&mut rng, len);
            for (pre, post) in URL_CONTEXTS {
                one(h, &format!("{pre}{w}{post}"));
            }
            one(h, &format!("https://{w}.example.org:8443/{w}"));
            one(h, &format!("{w}:{w}@{w}.example.org"));
        }
    }

    fn fixed(h: &mut u64) -> Vec<(String, String)> {
        let secrets = [
            "Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5Ao",
            "hunter22xyz",
            "a1b2c3d4e5f60718293a4b5c6d7e8f90",
            "Pq9!xK2#mT4$vB7",
            "ghp_Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5AoXiV1",
            "AKIAZQ7VK2MT4XPW9RBN",
            "sk-Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5Ao",
            "password=Zq7vK2mT4xPw9R",
            "-----BEGIN PRIVATE KEY-----",
            "https://alice:Zq7vK2mT4xPw9R@db.example/x",
        ];
        let mut planted = Vec::new();
        for sec in secrets {
            let bytes = sec.as_bytes();
            let forms = [
                sec.to_string(),
                b64_encode(bytes, false, true),
                b64_encode(bytes, false, false),
                b64_encode(bytes, true, false),
                hex_encode(bytes),
                hex_encode(bytes).to_uppercase(),
                pct_encode(sec),
                pct_encode_some(sec),
                u_escape(sec),
                fullwidth(sec),
                sec.chars()
                    .flat_map(|c| [c, '\u{200B}'])
                    .collect::<String>(),
                b64_encode(b64_encode(bytes, false, true).as_bytes(), false, true),
                pct_encode(&b64_encode(bytes, false, true)),
            ];
            for form in forms {
                for (pre, post) in [
                    ("", ""),
                    ("x ", " y"),
                    ("data=", ""),
                    ("é ", ""),
                    ("\"", "\""),
                    ("path/", "/tail"),
                    ("\\n", "\\n"),
                    ("msg: ", ""),
                ] {
                    let line = format!("{pre}{form}{post}");
                    one(h, &line);
                    planted.push((sec.to_string(), line));
                }
            }
        }
        let lines = [
            "kernel: eth0: link up 1000Mbps, address 00:1A:2B:3C:4D:5E and 00-1a-2b-3c-4d-5f",
            "src 10.0.0.1 dst 010.000.002.001 gw 0.0.0.0 lo 127.0.0.1 b 255.255.255.255 bad 256.1.1.1",
            "v6 ::1 :: fe80::1%eth0 2001:db8::ff00:42:8329 ::ffff:192.0.2.1 d::f std::fmt::Display a:b:c",
            "v6 2001:db8:0:0:0:0:0:1 and 2001:db8::1: down; 1:2:3:4:5:6:7:8 x1:2::3y",
            "mail Alice@Example.ORG, bob.smith+tag@sub.example.co.uk; not@an@email @x a@b",
            "files /home/alice/.ssh/id /Users/bob/Library /home/<user>/x /Users/Shared/y /home/carol",
            "ansi \u{1b}[1;31mERR\u{1b}[0m ctl \u{7}bell\u{8}bs\ttab nul\u{0}x \u{1b}]0;title\u{7}",
            "-----BEGIN RSA PRIVATE KEY----- abc -----END RSA PRIVATE KEY----- after",
            "-----BEGIN PRIVATE KEY----- cut off with no end",
            "-----BEGIN CERTIFICATE----- public stuff -----END CERTIFICATE-----",
            "jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.c2lnbmF0dXJlMTIzNDU2/K6qqZq7vK2mT ok",
            "mysql -pZq7vK2mT4xP -uroot; gcc -pthread -p2222 -pedantic -p8080:80 sshpass -pHunter22xyz x",
            "api key: Zq7vK2mT4xPw with password Xy7Zq7vK2mT4 and secret abc and token ab1",
            "AWS_SECRET_ACCESS_KEY wJalrXUtnFEMI/K7MDENG/bPxRfiCYzq7vK2mT4x then wJalrXUtnFEMI/K7MDENG/bPxRfiCYzq7vK2mT5x",
            "aws id AKIAZQ7VK2MT4XPW9RBN secret Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5AoXiV1/+ab end",
            "AKIAAKIAZQ7VK2MT4XPW9RBN ASIAZQ7VK2MT4XPW9RBNxyz AIDAZQ7VK2MT4XPW9RBN12 AKIAlowercasexyz1234567890",
            "{\\\"password\\\":\\\"hunter22xyz\\\",\\\"user\\\":\\\"bob\\\"} \"accessToken\": \"Zq7vK2mT4xPw9R\"",
            "--token Zq7vK2mT4xPw9R -password=hunter22xyz --api-key 'Zq7vK2mT4xPw9R' DBPASSWORD=hunter22xyz",
            "host: token = x; msg: password=\"hunter22xyz\" ok; client_secret = abc123def456",
            "x_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAApassword=hunter22xyz",
            "pw=Zq7vK2mT4xPw9R tkn=Zq7vK2mT4xPw9R X-Upstream-Key: Zq7vK2mT4xPw9R bearerValue=Zq7vK2mT4xPw9R",
            "Bearer Zq7vK2mT4xPw9RbN3cYd Basic dXNlcjpwYXNzMTIz Basic QWxhZGRpbjpvcGVuMTIz Token Zq7vK2mT4xPw9R",
            "docker pull img@sha256:4ccf315a21b0e4cc02ab1e7c18851dac58970cfadcba6114b8d70f4dd23524de ok",
            "sha256:48aa4ccf315a21b0e4cc02ab1e7c1885 md5:54dc3a3868d80588acc2cbdb6dc90615 sha1:da39a3ee5e6b4b0d3255bfef95601890afd80709",
            "SHA256:Zx9yW8vU7tS6rQ5pO4nM3lK2jI1hG0fEdCbAq7Rw3Tk SHA256:Zx9yW8vU7tS6rQ5pO4nM3lK2jI1hG0fEdCbAq7Rw3Tk00",
            "ExampleServiceConfigurationLoader2026 x86_64-linux-gnu-gcc-13 nginx-deployment-66b6c48dd5-4jq2n",
            "Temperature_Celsius changed from 64 to 62; 2026-12-17T10:11:12.123456Z 1.2.3+build.5 0x7fffdeadbeef",
            "id 123e4567-e89b-12d3-a456-426614174000 uuid 123e4567e89b12d3a456426614174000 item 123E4567E89B12D3A456426614174000",
            "git: HEAD is now at b3f8a472829173df4ea92168ec4eb2d7775a2dff msg; commit b3f8a472829173df4ea92168ec4eb2d7775a2df",
            "commit_hash=b3f8a472829173df4ea92168ec4eb2d7775a2dff revision B3F8A472829173DF4EA92168EC4EB2D7775A2DFF",
            "nginx: request_id=6261893c930b99b6b2cd09009030b4e0 trace_id: 00-1dd74ae78c45cb5ff0c34666a6b0d29d-7a1be36a5af354e4-01",
            "wg: peer wbxYc55q5qUauhY3YStyfIoZuC/cBc2PGO9E6KUYpG8= and wbxYc55q5qUauhY3YStyfIoZuC/cBc2PGO9E6KUYpG9=",
            "PublicKey = wbxYc55q5qUauhY3YStyfIoZuC/cBc2PGO9E6KUYpG8= PrivateKey = wbxYc55q5qUauhY3YStyfIoZuC/cBc2PGO9E6KUYpG8=",
            "path /srv/data/Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5Ao/files /a/b/c/d/e a/b/Zq7vK2mT4xPw9RbN3cYdLs8H/x",
            "https://u:p@host.example:8443/path@x host:8443/path@x user@host.example:/srv http://nas-01:8096/Items",
            "weird \u{0430}ccess \u{FF50}assword=Zq7vK2mT4xP \u{200B}token=Zq7vK2mT4xPw9R \u{0391}KIAZQ7VK2MT4XPW9RBN",
            "emoji \u{1F600} secret=Zq7vK2mT4xPw9R \u{1F600}\u{1F600} token:Zq7vK2mT4xPw9RbN3cYdLs8H \u{00e9}\u{00e9} ok",
            "empty password= and then password: and token=  x and secret:",
            "k=v;password=Zq7vK2mT4xPw9R;x=y&token=Aq7vK2mT4xPw9R&z=1,secret=Bq7vK2mT4xPw9R",
        ];
        for l in lines {
            one(h, l);
        }
        planted
    }

    /// Lines that a scrubber sees one after the other: a secret cut at the end
    /// of a line, a token split over two or three lines, an AWS key id cut at
    /// every position, a private key block.
    fn sessions(h: &mut u64) {
        let tok = "Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5AoXiV1kWtB";
        for cut in 1..tok.len() {
            run(
                h,
                &[
                    format!("x {}", &tok[..cut]),
                    tok[cut..].to_string(),
                    "next line here".into(),
                ],
            );
            run(
                h,
                &[
                    tok[..cut].to_string(),
                    format!("{} tail", &tok[cut..]),
                    "next".into(),
                ],
            );
        }
        let aws = "AKIAZQ7VK2MT4XPW9RBN";
        for cut in 1..aws.len() {
            run(
                h,
                &[
                    format!("id {}", &aws[..cut]),
                    format!("{} rest", &aws[cut..]),
                ],
            );
        }
        let long = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYzq7vK2mT4x";
        for cut in [5, 12, 20, 33] {
            run(
                h,
                &[
                    format!("aws secret {}", &long[..cut]),
                    long[cut..].to_string(),
                    "z".into(),
                ],
            );
        }
        let three = [(10usize, 25usize), (3, 30), (20, 21), (1, 2), (38, 39)];
        for (a, b) in three {
            run(
                h,
                &[
                    format!("x {}", &tok[..a]),
                    tok[a..b].to_string(),
                    tok[b..].to_string(),
                    "after".into(),
                ],
            );
            run(
                h,
                &[
                    tok[..a].to_string(),
                    tok[a..b].to_string(),
                    tok[b..].to_string(),
                    tok[..a].to_string(),
                    "after".into(),
                ],
            );
        }
        for first in [
            "password=",
            "password:",
            "Authorization: Bearer",
            "Authorization:",
            "token =",
            "api key:",
            "secret",
            "password=Zq7vK2mT4xP",
            "Authorization: Bearer Zq7vK2mT4xPw",
            "token: ab",
            "password is",
            "x --password",
            "mysql -p",
        ] {
            for second in [
                "Zq7vK2mT4xPw9R rest of it",
                "plain words here",
                "2026-12-17 10:11:12 start",
                "ab1",
                "key=value more",
                "Zq7vK2mT4xPw9R",
                "",
                "  indented",
                "=padded==",
            ] {
                run(h, &[first.to_string(), second.to_string(), "third".into()]);
            }
        }
        for pem_lines in [0usize, 1, 3] {
            let mut v = vec!["-----BEGIN RSA PRIVATE KEY-----".to_string()];
            for i in 0..pem_lines {
                v.push(format!(
                    "MIIBVQIBADANBgkqhkiG9w0BAQEFAASCAT8wggE7AgEAAkEA{i}"
                ));
            }
            v.push("-----END RSA PRIVATE KEY----- tail".into());
            v.push("after".into());
            run(h, &v);
        }
        // Addresses keep their numbers for the life of one scrubber.
        run(
            h,
            &[
                "a 192.0.2.1 b 192.0.2.2".to_string(),
                "again 192.0.2.2 and 192.0.2.1 and 192.0.2.3".to_string(),
                "v6 2001:db8::1 2001:db8::2 2001:db8::1".to_string(),
            ],
        );
        let mut s = Scrubber::with_config(ScrubConfig {
            max_addresses: 2,
            ..ScrubConfig::default()
        });
        for l in [
            "a 192.0.2.1 b 192.0.2.2 c 192.0.2.3 d 192.0.2.1",
            "a 2001:db8::1 b 2001:db8::2 c 2001:db8::3 d 2001:db8::1",
        ] {
            let r = s.scrub(l);
            fnv(h, &r.text);
        }
        assert!(s.clean("e 192.0.2.4").contains("<ip4:many>"));
    }

    pub fn corpus_digests() -> [u64; 4] {
        let start = 0xcbf2_9ce4_8422_2325u64;
        let (mut a, mut b, mut c, mut d) = (start, start, start, start);
        sweep(&mut a);
        urls(&mut b);
        let planted = fixed(&mut c);
        for (secret, line) in &planted {
            // Planted secrets that were removed in plain form must not be
            // readable back from the output of any line the scrubber changed.
            let out = Scrubber::new().clean(line);
            if line.contains(secret.as_str()) {
                let needle = &secret[secret.len().min(12)..];
                if needle.len() >= 8 && !secret.starts_with("-----") {
                    assert!(
                        !out.contains(needle) || secret.starts_with("https://"),
                        "{line} -> {out}"
                    );
                }
            }
        }
        sessions(&mut d);
        [a, b, c, d]
    }

    fn the_corpus_scrubs_the_way_it_did() {
        let got = corpus_digests();
        // Blessed from a run on the code at the time of FT-1170 (read through
        // for leaks first; see the leak checks above and in `fixed`). The second
        // digest (`urls`) was re-blessed for FT-1231: the lines `scp <tok>@host` and
        // `<tok>:<tok>@host` with a `/` in a base64 token now read `<secret>` for the
        // user part (see the PR). The fourth (`sessions`) was re-blessed for FT-1232:
        // a key id with ten or more characters after `AKIA` (cut short at the end
        // of a line) now reads `<aws-key>` where it read `<secret>` (see the PR).
        // The first three were re-blessed for FT-1338 to FT-1352 (all moves only
        // cut more; 11 texts changed, checked one by one against the old output,
        // the old visible text is always a superset of the new): (1) a bare
        // 40-60 character upper-case-and-digit token (`K8XT9...REM6K`, bare, after
        // `SHA256:`, with `=` or `==`, after a glued letter) used to read as an
        // identifier by word-likeness and now reads `<secret>` (4.6 bits per
        // character, class change at 30%, FT-1340); (2) in front of an `@` every
        // segment but the last is credential, so `<secret>/x/<secret>@host` is
        // `<secret>/<secret>/<secret>@host` (FT-1350); (3) the WireGuard line
        // `PublicKey = X PrivateKey = X` loses the identical copy too (a value cut
        // once goes from the rest of the line, FT-1352). `sessions` did not move.
        // The first two were re-blessed again for FT-1337, FT-1386, FT-1406: a random
        // token of 32 or more characters under 60% word-like with 4.3 bits and a
        // class change at 33% (and not in camel case), and a small-letters-and-digits
        // token with its digits in four runs, now read `<secret>`. 170 of the 72578
        // lines and checks of this file and `kill_scrub_edges.rs` changed, each
        // compared with the old output: 169 went from visible to `<secret>`, one
        // moved the cut inside a token (an AWS prefix in the middle of a token no
        // longer ends the cut; two padding `=` of a four-`=` tail stay). Nothing
        // else that was hidden is shown: a token in front of `@host.example` still
        // reads `<email>` with its host.
        // The third (`fixed`) was re-blessed for FT-1560; one line moved, compared
        // with the old output, and only hides more: `pw=` is a password name now,
        // so its value and the copies of it go.
        // The first two were re-blessed for FT-1445. 18 texts moved, compared in
        // CI with the output of the code before, and all only hide more: a local
        // part over 64 characters in front of `@host.example` that no rule read
        // as a token now reads `<secret>`, and what stood in front of an
        // `<email>` (`+`, `-`, `c/6afujm`'s end) goes into it. Eight lines count
        // one more `high_entropy` for it.
        // The second (`urls`) was re-blessed for FT-1944. 6 texts moved, compared
        // in CI with the output of the code before, and all only hide more: in
        // `<secret>:Jx4QP/3OF5p7/<email>` the piece of the token left in front of
        // the `<email>` now reads `<secret>` too, and each counts one
        // `key_value` for it.
        let want: [u64; 4] = [
            0xdf14_f447_c14f_a13d,
            0x28e3_fe6e_0fb3_f5bb,
            0xc5d7_599e_2e72_1d40,
            0xce1e_8fbc_37af_4f2d,
        ];
        assert_eq!(got, want, "digests now: {got:#018x?}");
    }

    fn corpus_secrets_do_not_leak() {
        // A random token after a secret key name is gone for every length that
        // a key=value rule takes.
        let mut rng = Rng(0x005E_C2E7);
        for alpha in [B64, B64U, ALNUM, HEXL] {
            for len in 8..=72usize {
                let tok = token(&mut rng, alpha, len);
                for pre in [
                    "token=",
                    "password: ",
                    "api_key=",
                    "Authorization: Bearer ",
                    "secret=",
                ] {
                    let out = clean(&format!("{pre}{tok} end"));
                    assert!(!out.contains(&tok), "{pre}{tok} -> {out}");
                }
            }
        }
        // A long random token of 32 or more characters goes anywhere.
        for alpha in [B64, B64U, ALNUM, HEXL, HEXM] {
            for len in 32..=72usize {
                let tok = token(&mut rng, alpha, len);
                let out = clean(&format!("value {tok} end"));
                assert!(!out.contains(&tok[..16]), "{tok} -> {out}");
            }
        }
        // The entropy of a token of one repeated character is zero.
        assert!(entropy("aaaa") < 0.001);
        assert!(!looks_secret("aaaaaaaaaaaaaaaaaaaaaaaa"));
    }
}
mod old {

    use kora_core::scrub_old::{ScrubConfig, Scrubber, entropy, looks_secret};

    // ------------------------------------------------------------------ helpers

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    const HEXL: &[u8] = b"0123456789abcdef";
    const HEXU: &[u8] = b"0123456789ABCDEF";
    const HEXM: &[u8] = b"0123456789abcdefABCDEF";
    const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    const B64U: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    const LOWER: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
    const UPNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    const DIGITS: &[u8] = b"0123456789";
    const LOWNUM: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";

    const ALPHABETS: &[&[u8]] = &[
        HEXL, HEXU, HEXM, B64, B64U, ALNUM, LOWER, UPNUM, DIGITS, LOWNUM,
    ];

    const WORDS: &[&str] = &[
        "config",
        "service",
        "handler",
        "loader",
        "factory",
        "request",
        "session",
        "storage",
        "manager",
        "buffer",
        "kernel",
        "device",
        "driver",
        "network",
        "monitor",
        "backup",
        "Task",
        "Data",
        "Example",
        "Temperature",
        "Celsius",
        "deployment",
        "worker",
        "queue",
        "cache",
    ];

    fn token(rng: &mut Rng, alpha: &[u8], len: usize) -> String {
        (0..len)
            .map(|_| char::from(alpha[rng.below(alpha.len())]))
            .collect()
    }

    /// A name made of words: camel, snake, kebab or run together, with a digit
    /// tail now and then, cut to `len` characters when it is longer.
    fn wordy(rng: &mut Rng, len: usize) -> String {
        let style = rng.below(4);
        let mut out = String::new();
        while out.len() < len {
            let w = WORDS[rng.below(WORDS.len())];
            match style {
                0 => out.push_str(w),
                1 => {
                    if !out.is_empty() {
                        out.push('_');
                    }
                    out.push_str(&w.to_ascii_lowercase());
                }
                2 => {
                    if !out.is_empty() {
                        out.push('-');
                    }
                    out.push_str(&w.to_ascii_lowercase());
                }
                _ => out.push_str(&w.to_ascii_lowercase()),
            }
            if rng.below(3) == 0 {
                out.push_str(&rng.below(100).to_string());
            }
        }
        out.truncate(len);
        out
    }

    fn fnv(h: &mut u64, s: &str) {
        crate::OUT.with(|o| o.borrow_mut().push(s.to_string()));
        for b in s.bytes() {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(0x0000_0100_0000_01B3);
        }
    }

    /// Scrub `lines` with one scrubber and fold every output and its counts
    /// into `h`.
    fn run(h: &mut u64, lines: &[String]) -> Vec<String> {
        let mut s = Scrubber::new();
        let mut outs = Vec::new();
        for l in lines {
            let r = s.scrub(l);
            fnv(h, &r.text);
            fnv(
                h,
                &format!("{:?}|{}\n", r.redactions.counts, r.truncated_bytes),
            );
            outs.push(r.text);
        }
        outs
    }

    fn one(h: &mut u64, line: &str) -> String {
        run(h, &[line.to_string()]).remove(0)
    }

    fn b64_encode(data: &[u8], url: bool, pad: bool) -> String {
        let tab: &[u8] = if url { B64U } else { B64 };
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let n = chunk.len();
            let v = (u32::from(chunk[0]) << 16)
                | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
                | u32::from(*chunk.get(2).unwrap_or(&0));
            for i in 0..=n {
                out.push(char::from(tab[((v >> (18 - 6 * i)) & 63) as usize]));
            }
            if pad {
                for _ in n..3 {
                    out.push('=');
                }
            }
        }
        out
    }

    fn hex_encode(data: &[u8]) -> String {
        data.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn pct_encode(s: &str) -> String {
        s.bytes().map(|b| format!("%{b:02X}")).collect()
    }

    fn pct_encode_some(s: &str) -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_string()
                } else {
                    format!("%{:02X}", c as u32)
                }
            })
            .collect()
    }

    fn u_escape(s: &str) -> String {
        s.chars().map(|c| format!("\\u{:04x}", c as u32)).collect()
    }

    fn fullwidth(s: &str) -> String {
        s.chars()
            .map(|c| {
                if ('!'..='~').contains(&c) {
                    char::from_u32(c as u32 + 0xFEE0).unwrap_or(c)
                } else {
                    c
                }
            })
            .collect()
    }

    // ------------------------------------------------------------- explicit tests

    fn clean(line: &str) -> String {
        Scrubber::new().clean(line)
    }

    fn counts_total_and_secret_kinds_are_exact() {
        let mut s = Scrubber::new();
        let r = s.scrub("password=Zq7vK2mT4xP and host 192.0.2.5 and 192.0.2.6");
        assert_eq!(r.redactions.counts.get("key_value"), Some(&1));
        assert_eq!(r.redactions.counts.get("ipv4"), Some(&2));
        assert_eq!(r.redactions.total(), 3);
        assert!(r.redactions.any_secret());
        // Addresses alone are privacy rules, not secrets.
        let r = s.scrub("host 192.0.2.5 and fe80::1:2 and aa:bb:cc:dd:ee:ff");
        assert!(r.redactions.total() >= 3);
        assert!(!r.redactions.any_secret(), "{:?}", r.redactions);
        // Nothing removed.
        let r = s.scrub("all quiet on the western front");
        assert_eq!(r.redactions.total(), 0);
        assert!(!r.redactions.any_secret());
    }

    fn an_address_hiding_in_an_encoding_does_not_make_it_a_secret_run() {
        // Percent-encoded dots: the decoded form has only an address, which is
        // not something to hide, so the line stays as written.
        let line = "peer 192%2E0%2E2%2E55 up";
        assert_eq!(clean(line), line);
    }

    fn every_counter_counts_each_removal_once() {
        let cases: &[(&str, &str, u32)] = &[
            (
                "ansi \u{1b}[31mred\u{1b}[0m and \u{1b}[1mbold\u{1b}[0m",
                "escape",
                4,
            ),
            (
                "https://u1:p4ssw0rd@db.example/x https://u2:q7ssw0rd@db.example/y",
                "url_credentials",
                2,
            ),
            (
                "user:p4ssw0rd1@host.example.org and bob:q7ssw0rd2@host.example.org",
                "url_credentials",
                2,
            ),
            (
                "a=eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.c2lnbmF0dXJlMTIzNDU2 b=eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiI1Njc4In0.c2lnbmF0dXJlNjU0MzIx",
                "jwt",
                2,
            ),
            (
                "t1 ghp_Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5AoXiV1 t2 ghp_Aq7vK2mT4xPw9RbN3cYdLs8HfJgUe5AoXiV1",
                "github",
                2,
            ),
            ("AKIAZQ7VK2MT4XPW9RBN and AKIAAQ7VK2MT4XPW9RBN", "aws", 2),
            (
                "xoxb-1234567890-abcdefghijkl-ZQ7vK2mT4xPw9RbN3cYd and xoxb-1234567891-abcdefghijkl-ZQ7vK2mT4xPw9RbN3cYe",
                "slack",
                2,
            ),
            (
                "sk-Zq7vK2mT4xPw9RbN3cYdLs8H and sk-Aq7vK2mT4xPw9RbN3cYdLs8H",
                "api_key",
                2,
            ),
            (
                "Authorization: Bearer Zq7vK2mT4xPw9RbN3cYd; Proxy-Authorization: Basic Aq7vK2mT4xPw9RbN3cYd",
                "auth_header",
                2,
            ),
            ("password=hunter22xyz token=Zq7vK2mT4xPw", "key_value", 2),
            ("mail a@example.org and b@example.org", "email", 2),
            ("in /home/alice/x and /Users/bob/y", "home_path", 2),
            ("a 192.0.2.5 b 192.0.2.6 c 192.0.2.5", "ipv4", 3),
            ("a 2001:db8::1 b 2001:db8::2", "ipv6", 2),
            ("a aa:bb:cc:dd:ee:ff b 11:22:33:44:55:66", "mac", 2),
            (
                "a Zq7vK2mT4xPw9RbN3cYdLs8H b Aq7vK2mT4xPw9RbN3cYdLs8H",
                "high_entropy",
                2,
            ),
        ];
        for (line, kind, want) in cases {
            let r = Scrubber::new().scrub(line);
            assert_eq!(
                r.redactions.counts.get(kind),
                Some(want),
                "{kind}: {line} -> {} {:?}",
                r.text,
                r.redactions.counts
            );
        }
    }

    fn the_cap_cuts_and_says_how_much() {
        let mut s = Scrubber::with_config(ScrubConfig {
            max_bytes: 10,
            ..ScrubConfig::default()
        });
        // A cut at a blank: nothing masked, 9 bytes dropped.
        let r = s.scrub("0123456789 abcdefgh");
        assert_eq!(r.text, "0123456789 [truncated 9 bytes]");
        assert_eq!(r.truncated_bytes, 9);
        // A cut inside a token of 5 or more bytes: that token is masked.
        let r = s.scrub("xx 1234567890abcdef");
        assert_eq!(r.text, "xx <secret> [truncated 9 bytes]");
        // A cut inside a short token (4 bytes) stays.
        let r = s.scrub("xxxxxx 12345678");
        assert_eq!(r.text, "xxxxxx 123 [truncated 5 bytes]");
        // The byte before the cut is a blank: the next token is whole.
        let r = s.scrub("xxxxxxxxx abcdef");
        assert_eq!(r.text, "xxxxxxxxx  [truncated 6 bytes]");
        // The byte after the cut is a blank: the token ends there.
        let r = s.scrub("xxxxxxxxxx abcdef");
        assert_eq!(r.text, "xxxxxxxxxx [truncated 7 bytes]");
        // A cut one byte earlier than the blank: the token is cut at its end.
        let r = s.scrub("xxxxxxxxx yyyyyyy");
        assert_eq!(r.truncated_bytes, 7);
        // Under the cap: untouched, nothing cut.
        let r = s.scrub("short");
        assert_eq!(r.text, "short");
        assert_eq!(r.truncated_bytes, 0);
        // A cap of zero cuts everything and does not panic.
        let mut z = Scrubber::with_config(ScrubConfig {
            max_bytes: 0,
            ..ScrubConfig::default()
        });
        let r = z.scrub("abc def");
        assert_eq!(r.text, " [truncated 7 bytes]");
        assert_eq!(r.truncated_bytes, 7);
        // Exactly the cap: no cut.
        let r = s.scrub("0123456789");
        assert_eq!(r.text, "0123456789");
        assert_eq!(r.truncated_bytes, 0);
    }

    fn a_private_key_block_stays_open_for_512_lines() {
        let mut s = Scrubber::new();
        s.scrub("-----BEGIN PRIVATE KEY-----");
        assert!(s.in_private_key());
        for i in 1..=511 {
            let r = s.scrub("MIIBVQIBADANBgkqhkiG9w0BAQEFAASCAT8wggE7AgEAAkEA");
            assert_eq!(r.text, "<private-key>", "body line {i}");
            assert!(s.in_private_key(), "open after body line {i}");
        }
        // The 512th body line is still inside; after it the block is lost.
        let r = s.scrub("MIIBVQIBADANBgkqhkiG9w0BAQEFAASCAT8wggE7AgEAAkEA");
        assert_eq!(r.text, "<private-key>");
        assert!(!s.in_private_key());
        assert_eq!(s.clean("hello world"), "hello world");
    }

    fn every_look_alike_letter_folds_to_its_ascii_letter() {
        // (look-alike, the letter it stands for), one per arm of the fold.
        let table: &[(char, char)] = &[
            ('\u{0430}', 'a'),
            ('\u{0441}', 'c'),
            ('\u{0501}', 'd'),
            ('\u{0435}', 'e'),
            ('\u{04BB}', 'h'),
            ('\u{0456}', 'i'),
            ('\u{03B9}', 'i'),
            ('\u{0458}', 'j'),
            ('\u{04CF}', 'l'),
            ('\u{043E}', 'o'),
            ('\u{03BF}', 'o'),
            ('\u{0440}', 'p'),
            ('\u{051B}', 'q'),
            ('\u{0455}', 's'),
            ('\u{03BD}', 'v'),
            ('\u{051D}', 'w'),
            ('\u{0445}', 'x'),
            ('\u{0443}', 'y'),
            ('\u{0410}', 'A'),
            ('\u{0391}', 'A'),
            ('\u{0412}', 'B'),
            ('\u{0392}', 'B'),
            ('\u{0421}', 'C'),
            ('\u{0415}', 'E'),
            ('\u{0395}', 'E'),
            ('\u{041D}', 'H'),
            ('\u{0397}', 'H'),
            ('\u{0406}', 'I'),
            ('\u{0399}', 'I'),
            ('\u{0408}', 'J'),
            ('\u{041A}', 'K'),
            ('\u{039A}', 'K'),
            ('\u{041C}', 'M'),
            ('\u{039C}', 'M'),
            ('\u{039D}', 'N'),
            ('\u{041E}', 'O'),
            ('\u{039F}', 'O'),
            ('\u{0420}', 'P'),
            ('\u{03A1}', 'P'),
            ('\u{0405}', 'S'),
            ('\u{0422}', 'T'),
            ('\u{03A4}', 'T'),
            ('\u{0425}', 'X'),
            ('\u{03A7}', 'X'),
            ('\u{0423}', 'Y'),
            ('\u{03A5}', 'Y'),
            ('\u{0396}', 'Z'),
        ];
        for (look, ascii) in table {
            // A GitHub token with the look-alike in its body: only after the
            // fold is it 36 letters and digits.
            let body = "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8";
            let line = format!("tok ghp_{}{look}{} end", &body[..20], &body[21..]);
            let out = clean(&line);
            assert!(
                out.contains("<github-token>"),
                "{look:?} for {ascii}: {out}"
            );
            assert!(out.is_ascii(), "{look:?}: {out}");
            assert!(!out.contains("A1b2C3d4"), "{look:?}: {out}");
            // The folded letter is the one that was meant: the body decodes to
            // the same token as with the plain letter.
            let plain = format!("tok ghp_{}{ascii}{} end", &body[..20], &body[21..]);
            assert_eq!(out, clean(&plain), "{look:?} for {ascii}");
        }
        // Zero-width characters and the soft hyphen are dropped, full-width
        // letters become ASCII.
        for z in [
            '\u{200B}', '\u{200C}', '\u{200D}', '\u{2060}', '\u{FEFF}', '\u{00AD}',
        ] {
            let line = format!(
                "tok ghp_{}{z}{} end",
                &"A1b2C3d4E5f6G7h8I9j0"[..10],
                "K1l2M3n4O5p6Q7r8S9t0U1v2W3x4"
            );
            let out = clean(&line);
            assert!(out.contains("<github-token>"), "{z:?}: {out}");
        }
        let out = clean(&format!(
            "tok {} end",
            fullwidth("ghp_A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8")
        ));
        assert!(out.contains("<github-token>"), "{out}");
    }

    // ------------------------------------------------------------------- corpus

    const CONTEXTS: &[(&str, &str)] = &[
        ("", ""),
        ("value ", " end"),
        ("x=", ""),
        ("token=", " ok"),
        ("password: ", ""),
        ("user:", "@host.example"),
        ("https://", "@host.example/"),
        ("https://host.example/", ""),
        ("/var/lib/", "/x"),
        ("sha256:", ""),
        ("SHA256:", " ok"),
        ("Authorization: Bearer ", ""),
        ("-p", ""),
        ("é", ""),
        ("日本", "日本"),
        ("\\n", ""),
        ("k=\"", "\""),
        ("commit ", ""),
        ("request_id=", ""),
        ("peer ", ""),
        ("item_id=", " done"),
        ("secret ", " done"),
        (" ", " "),
        ("a/", "/b"),
        ("md5:", ""),
        ("mysql -p", " db"),
        ("--password ", ""),
        ("api key: ", "."),
    ];

    const URL_CONTEXTS: &[(&str, &str)] = &[
        ("redis://", ""),
        ("https://", "@host.example"),
        ("https://", "/path"),
        ("https://", ":8443/x"),
        ("postgres://app:", "@db.example/x"),
        ("ftp://:", "@files.example"),
    ];

    fn sweep(h: &mut u64) {
        let mut rng = Rng(0x00C0_FFEE);
        for alpha in ALPHABETS {
            for len in 1..=72usize {
                for round in 0..2usize {
                    let tok = token(&mut rng, alpha, len);
                    let pick = (len * 7 + round * 13 + alpha[0] as usize) % CONTEXTS.len();
                    for k in 0..3 {
                        let (pre, post) = CONTEXTS[(pick + k * 9) % CONTEXTS.len()];
                        one(h, &format!("{pre}{tok}{post}"));
                    }
                    for pad in ["=", "=="] {
                        one(h, &format!("val {tok}{pad} end"));
                    }
                }
            }
        }
        for len in 1..=72usize {
            for round in 0..2usize {
                let tok = wordy(&mut rng, len);
                for k in 0..4 {
                    let (pre, post) = CONTEXTS[(len * 3 + round + k * 7) % CONTEXTS.len()];
                    one(h, &format!("{pre}{tok}{post}"));
                }
                one(h, &format!("/usr/lib/{tok}/{tok}"));
                one(h, &format!("{tok}-{tok}-{round}x"));
            }
        }
    }

    fn urls(h: &mut u64) {
        let mut rng = Rng(0x00BA_DCAB);
        for alpha in [B64, B64U, HEXL, ALNUM, LOWNUM, HEXM] {
            for len in 1..=72usize {
                let tok = token(&mut rng, alpha, len);
                for (pre, post) in URL_CONTEXTS {
                    one(h, &format!("{pre}{tok}{post}"));
                }
                one(h, &format!("see https://host.example/a/{tok}/b?x=1"));
                one(h, &format!("{tok}:{tok}@host.example.org"));
                one(h, &format!("scp {tok}@host.example:/srv"));
            }
        }
        let mut rng = Rng(0x00D0_0D1E);
        for len in 1..=60usize {
            let w = wordy(&mut rng, len);
            for (pre, post) in URL_CONTEXTS {
                one(h, &format!("{pre}{w}{post}"));
            }
            one(h, &format!("https://{w}.example.org:8443/{w}"));
            one(h, &format!("{w}:{w}@{w}.example.org"));
        }
    }

    fn fixed(h: &mut u64) -> Vec<(String, String)> {
        let secrets = [
            "Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5Ao",
            "hunter22xyz",
            "a1b2c3d4e5f60718293a4b5c6d7e8f90",
            "Pq9!xK2#mT4$vB7",
            "ghp_Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5AoXiV1",
            "AKIAZQ7VK2MT4XPW9RBN",
            "sk-Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5Ao",
            "password=Zq7vK2mT4xPw9R",
            "-----BEGIN PRIVATE KEY-----",
            "https://alice:Zq7vK2mT4xPw9R@db.example/x",
        ];
        let mut planted = Vec::new();
        for sec in secrets {
            let bytes = sec.as_bytes();
            let forms = [
                sec.to_string(),
                b64_encode(bytes, false, true),
                b64_encode(bytes, false, false),
                b64_encode(bytes, true, false),
                hex_encode(bytes),
                hex_encode(bytes).to_uppercase(),
                pct_encode(sec),
                pct_encode_some(sec),
                u_escape(sec),
                fullwidth(sec),
                sec.chars()
                    .flat_map(|c| [c, '\u{200B}'])
                    .collect::<String>(),
                b64_encode(b64_encode(bytes, false, true).as_bytes(), false, true),
                pct_encode(&b64_encode(bytes, false, true)),
            ];
            for form in forms {
                for (pre, post) in [
                    ("", ""),
                    ("x ", " y"),
                    ("data=", ""),
                    ("é ", ""),
                    ("\"", "\""),
                    ("path/", "/tail"),
                    ("\\n", "\\n"),
                    ("msg: ", ""),
                ] {
                    let line = format!("{pre}{form}{post}");
                    one(h, &line);
                    planted.push((sec.to_string(), line));
                }
            }
        }
        let lines = [
            "kernel: eth0: link up 1000Mbps, address 00:1A:2B:3C:4D:5E and 00-1a-2b-3c-4d-5f",
            "src 10.0.0.1 dst 010.000.002.001 gw 0.0.0.0 lo 127.0.0.1 b 255.255.255.255 bad 256.1.1.1",
            "v6 ::1 :: fe80::1%eth0 2001:db8::ff00:42:8329 ::ffff:192.0.2.1 d::f std::fmt::Display a:b:c",
            "v6 2001:db8:0:0:0:0:0:1 and 2001:db8::1: down; 1:2:3:4:5:6:7:8 x1:2::3y",
            "mail Alice@Example.ORG, bob.smith+tag@sub.example.co.uk; not@an@email @x a@b",
            "files /home/alice/.ssh/id /Users/bob/Library /home/<user>/x /Users/Shared/y /home/carol",
            "ansi \u{1b}[1;31mERR\u{1b}[0m ctl \u{7}bell\u{8}bs\ttab nul\u{0}x \u{1b}]0;title\u{7}",
            "-----BEGIN RSA PRIVATE KEY----- abc -----END RSA PRIVATE KEY----- after",
            "-----BEGIN PRIVATE KEY----- cut off with no end",
            "-----BEGIN CERTIFICATE----- public stuff -----END CERTIFICATE-----",
            "jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.c2lnbmF0dXJlMTIzNDU2/K6qqZq7vK2mT ok",
            "mysql -pZq7vK2mT4xP -uroot; gcc -pthread -p2222 -pedantic -p8080:80 sshpass -pHunter22xyz x",
            "api key: Zq7vK2mT4xPw with password Xy7Zq7vK2mT4 and secret abc and token ab1",
            "AWS_SECRET_ACCESS_KEY wJalrXUtnFEMI/K7MDENG/bPxRfiCYzq7vK2mT4x then wJalrXUtnFEMI/K7MDENG/bPxRfiCYzq7vK2mT5x",
            "aws id AKIAZQ7VK2MT4XPW9RBN secret Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5AoXiV1/+ab end",
            "AKIAAKIAZQ7VK2MT4XPW9RBN ASIAZQ7VK2MT4XPW9RBNxyz AIDAZQ7VK2MT4XPW9RBN12 AKIAlowercasexyz1234567890",
            "{\\\"password\\\":\\\"hunter22xyz\\\",\\\"user\\\":\\\"bob\\\"} \"accessToken\": \"Zq7vK2mT4xPw9R\"",
            "--token Zq7vK2mT4xPw9R -password=hunter22xyz --api-key 'Zq7vK2mT4xPw9R' DBPASSWORD=hunter22xyz",
            "host: token = x; msg: password=\"hunter22xyz\" ok; client_secret = abc123def456",
            "x_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAApassword=hunter22xyz",
            "pw=Zq7vK2mT4xPw9R tkn=Zq7vK2mT4xPw9R X-Upstream-Key: Zq7vK2mT4xPw9R bearerValue=Zq7vK2mT4xPw9R",
            "Bearer Zq7vK2mT4xPw9RbN3cYd Basic dXNlcjpwYXNzMTIz Basic QWxhZGRpbjpvcGVuMTIz Token Zq7vK2mT4xPw9R",
            "docker pull img@sha256:4ccf315a21b0e4cc02ab1e7c18851dac58970cfadcba6114b8d70f4dd23524de ok",
            "sha256:48aa4ccf315a21b0e4cc02ab1e7c1885 md5:54dc3a3868d80588acc2cbdb6dc90615 sha1:da39a3ee5e6b4b0d3255bfef95601890afd80709",
            "SHA256:Zx9yW8vU7tS6rQ5pO4nM3lK2jI1hG0fEdCbAq7Rw3Tk SHA256:Zx9yW8vU7tS6rQ5pO4nM3lK2jI1hG0fEdCbAq7Rw3Tk00",
            "ExampleServiceConfigurationLoader2026 x86_64-linux-gnu-gcc-13 nginx-deployment-66b6c48dd5-4jq2n",
            "Temperature_Celsius changed from 64 to 62; 2026-12-17T10:11:12.123456Z 1.2.3+build.5 0x7fffdeadbeef",
            "id 123e4567-e89b-12d3-a456-426614174000 uuid 123e4567e89b12d3a456426614174000 item 123E4567E89B12D3A456426614174000",
            "git: HEAD is now at b3f8a472829173df4ea92168ec4eb2d7775a2dff msg; commit b3f8a472829173df4ea92168ec4eb2d7775a2df",
            "commit_hash=b3f8a472829173df4ea92168ec4eb2d7775a2dff revision B3F8A472829173DF4EA92168EC4EB2D7775A2DFF",
            "nginx: request_id=6261893c930b99b6b2cd09009030b4e0 trace_id: 00-1dd74ae78c45cb5ff0c34666a6b0d29d-7a1be36a5af354e4-01",
            "wg: peer wbxYc55q5qUauhY3YStyfIoZuC/cBc2PGO9E6KUYpG8= and wbxYc55q5qUauhY3YStyfIoZuC/cBc2PGO9E6KUYpG9=",
            "PublicKey = wbxYc55q5qUauhY3YStyfIoZuC/cBc2PGO9E6KUYpG8= PrivateKey = wbxYc55q5qUauhY3YStyfIoZuC/cBc2PGO9E6KUYpG8=",
            "path /srv/data/Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5Ao/files /a/b/c/d/e a/b/Zq7vK2mT4xPw9RbN3cYdLs8H/x",
            "https://u:p@host.example:8443/path@x host:8443/path@x user@host.example:/srv http://nas-01:8096/Items",
            "weird \u{0430}ccess \u{FF50}assword=Zq7vK2mT4xP \u{200B}token=Zq7vK2mT4xPw9R \u{0391}KIAZQ7VK2MT4XPW9RBN",
            "emoji \u{1F600} secret=Zq7vK2mT4xPw9R \u{1F600}\u{1F600} token:Zq7vK2mT4xPw9RbN3cYdLs8H \u{00e9}\u{00e9} ok",
            "empty password= and then password: and token=  x and secret:",
            "k=v;password=Zq7vK2mT4xPw9R;x=y&token=Aq7vK2mT4xPw9R&z=1,secret=Bq7vK2mT4xPw9R",
        ];
        for l in lines {
            one(h, l);
        }
        planted
    }

    /// Lines that a scrubber sees one after the other: a secret cut at the end
    /// of a line, a token split over two or three lines, an AWS key id cut at
    /// every position, a private key block.
    fn sessions(h: &mut u64) {
        let tok = "Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5AoXiV1kWtB";
        for cut in 1..tok.len() {
            run(
                h,
                &[
                    format!("x {}", &tok[..cut]),
                    tok[cut..].to_string(),
                    "next line here".into(),
                ],
            );
            run(
                h,
                &[
                    tok[..cut].to_string(),
                    format!("{} tail", &tok[cut..]),
                    "next".into(),
                ],
            );
        }
        let aws = "AKIAZQ7VK2MT4XPW9RBN";
        for cut in 1..aws.len() {
            run(
                h,
                &[
                    format!("id {}", &aws[..cut]),
                    format!("{} rest", &aws[cut..]),
                ],
            );
        }
        let long = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYzq7vK2mT4x";
        for cut in [5, 12, 20, 33] {
            run(
                h,
                &[
                    format!("aws secret {}", &long[..cut]),
                    long[cut..].to_string(),
                    "z".into(),
                ],
            );
        }
        let three = [(10usize, 25usize), (3, 30), (20, 21), (1, 2), (38, 39)];
        for (a, b) in three {
            run(
                h,
                &[
                    format!("x {}", &tok[..a]),
                    tok[a..b].to_string(),
                    tok[b..].to_string(),
                    "after".into(),
                ],
            );
            run(
                h,
                &[
                    tok[..a].to_string(),
                    tok[a..b].to_string(),
                    tok[b..].to_string(),
                    tok[..a].to_string(),
                    "after".into(),
                ],
            );
        }
        for first in [
            "password=",
            "password:",
            "Authorization: Bearer",
            "Authorization:",
            "token =",
            "api key:",
            "secret",
            "password=Zq7vK2mT4xP",
            "Authorization: Bearer Zq7vK2mT4xPw",
            "token: ab",
            "password is",
            "x --password",
            "mysql -p",
        ] {
            for second in [
                "Zq7vK2mT4xPw9R rest of it",
                "plain words here",
                "2026-12-17 10:11:12 start",
                "ab1",
                "key=value more",
                "Zq7vK2mT4xPw9R",
                "",
                "  indented",
                "=padded==",
            ] {
                run(h, &[first.to_string(), second.to_string(), "third".into()]);
            }
        }
        for pem_lines in [0usize, 1, 3] {
            let mut v = vec!["-----BEGIN RSA PRIVATE KEY-----".to_string()];
            for i in 0..pem_lines {
                v.push(format!(
                    "MIIBVQIBADANBgkqhkiG9w0BAQEFAASCAT8wggE7AgEAAkEA{i}"
                ));
            }
            v.push("-----END RSA PRIVATE KEY----- tail".into());
            v.push("after".into());
            run(h, &v);
        }
        // Addresses keep their numbers for the life of one scrubber.
        run(
            h,
            &[
                "a 192.0.2.1 b 192.0.2.2".to_string(),
                "again 192.0.2.2 and 192.0.2.1 and 192.0.2.3".to_string(),
                "v6 2001:db8::1 2001:db8::2 2001:db8::1".to_string(),
            ],
        );
        let mut s = Scrubber::with_config(ScrubConfig {
            max_addresses: 2,
            ..ScrubConfig::default()
        });
        for l in [
            "a 192.0.2.1 b 192.0.2.2 c 192.0.2.3 d 192.0.2.1",
            "a 2001:db8::1 b 2001:db8::2 c 2001:db8::3 d 2001:db8::1",
        ] {
            let r = s.scrub(l);
            fnv(h, &r.text);
        }
        assert!(s.clean("e 192.0.2.4").contains("<ip4:many>"));
    }

    pub fn corpus_digests() -> [u64; 4] {
        let start = 0xcbf2_9ce4_8422_2325u64;
        let (mut a, mut b, mut c, mut d) = (start, start, start, start);
        sweep(&mut a);
        urls(&mut b);
        let planted = fixed(&mut c);
        for (secret, line) in &planted {
            // Planted secrets that were removed in plain form must not be
            // readable back from the output of any line the scrubber changed.
            let out = Scrubber::new().clean(line);
            if line.contains(secret.as_str()) {
                let needle = &secret[secret.len().min(12)..];
                if needle.len() >= 8 && !secret.starts_with("-----") {
                    assert!(
                        !out.contains(needle) || secret.starts_with("https://"),
                        "{line} -> {out}"
                    );
                }
            }
        }
        sessions(&mut d);
        [a, b, c, d]
    }

    fn the_corpus_scrubs_the_way_it_did() {
        let got = corpus_digests();
        // Blessed from a run on the code at the time of FT-1170 (read through
        // for leaks first; see the leak checks above and in `fixed`). The second
        // digest (`urls`) was re-blessed for FT-1231: the lines `scp <tok>@host` and
        // `<tok>:<tok>@host` with a `/` in a base64 token now read `<secret>` for the
        // user part (see the PR). The fourth (`sessions`) was re-blessed for FT-1232:
        // a key id with ten or more characters after `AKIA` (cut short at the end
        // of a line) now reads `<aws-key>` where it read `<secret>` (see the PR).
        // The first three were re-blessed for FT-1338 to FT-1352 (all moves only
        // cut more; 11 texts changed, checked one by one against the old output,
        // the old visible text is always a superset of the new): (1) a bare
        // 40-60 character upper-case-and-digit token (`K8XT9...REM6K`, bare, after
        // `SHA256:`, with `=` or `==`, after a glued letter) used to read as an
        // identifier by word-likeness and now reads `<secret>` (4.6 bits per
        // character, class change at 30%, FT-1340); (2) in front of an `@` every
        // segment but the last is credential, so `<secret>/x/<secret>@host` is
        // `<secret>/<secret>/<secret>@host` (FT-1350); (3) the WireGuard line
        // `PublicKey = X PrivateKey = X` loses the identical copy too (a value cut
        // once goes from the rest of the line, FT-1352). `sessions` did not move.
        // The first two were re-blessed again for FT-1337, FT-1386, FT-1406: a random
        // token of 32 or more characters under 60% word-like with 4.3 bits and a
        // class change at 33% (and not in camel case), and a small-letters-and-digits
        // token with its digits in four runs, now read `<secret>`. 170 of the 72578
        // lines and checks of this file and `kill_scrub_edges.rs` changed, each
        // compared with the old output: 169 went from visible to `<secret>`, one
        // moved the cut inside a token (an AWS prefix in the middle of a token no
        // longer ends the cut; two padding `=` of a four-`=` tail stay). Nothing
        // else that was hidden is shown: a token in front of `@host.example` still
        // reads `<email>` with its host.
        // The third (`fixed`) was re-blessed for FT-1560; one line moved, compared
        // with the old output, and only hides more: `pw=` is a password name now,
        // so its value and the copies of it go.
        // The first two were re-blessed for FT-1445. 18 texts moved, compared in
        // CI with the output of the code before, and all only hide more: a local
        // part over 64 characters in front of `@host.example` that no rule read
        // as a token now reads `<secret>`, and what stood in front of an
        // `<email>` (`+`, `-`, `c/6afujm`'s end) goes into it. Eight lines count
        // one more `high_entropy` for it.
        // The second (`urls`) was re-blessed for FT-1944. 6 texts moved, compared
        // in CI with the output of the code before, and all only hide more: in
        // `<secret>:Jx4QP/3OF5p7/<email>` the piece of the token left in front of
        // the `<email>` now reads `<secret>` too, and each counts one
        // `key_value` for it.
        let want: [u64; 4] = [
            0xdf14_f447_c14f_a13d,
            0x28e3_fe6e_0fb3_f5bb,
            0xc5d7_599e_2e72_1d40,
            0xce1e_8fbc_37af_4f2d,
        ];
        assert_eq!(got, want, "digests now: {got:#018x?}");
    }

    fn corpus_secrets_do_not_leak() {
        // A random token after a secret key name is gone for every length that
        // a key=value rule takes.
        let mut rng = Rng(0x005E_C2E7);
        for alpha in [B64, B64U, ALNUM, HEXL] {
            for len in 8..=72usize {
                let tok = token(&mut rng, alpha, len);
                for pre in [
                    "token=",
                    "password: ",
                    "api_key=",
                    "Authorization: Bearer ",
                    "secret=",
                ] {
                    let out = clean(&format!("{pre}{tok} end"));
                    assert!(!out.contains(&tok), "{pre}{tok} -> {out}");
                }
            }
        }
        // A long random token of 32 or more characters goes anywhere.
        for alpha in [B64, B64U, ALNUM, HEXL, HEXM] {
            for len in 32..=72usize {
                let tok = token(&mut rng, alpha, len);
                let out = clean(&format!("value {tok} end"));
                assert!(!out.contains(&tok[..16]), "{tok} -> {out}");
            }
        }
        // The entropy of a token of one repeated character is zero.
        assert!(entropy("aaaa") < 0.001);
        assert!(!looks_secret("aaaaaaaaaaaaaaaaaaaaaaaa"));
    }
}
#[test]
fn dump_table() {
    for line in [
        "invalid token: \"user_token\": \"plover-Nqy5\"",
        "escaped secret: \"x-api-key\": \"plover-Nqy5",
        "creating secret: \"api-key\" = \"plover-Nqy5\"",
        "with secret: 'secret_key': 'plover-Nqy5'",
        "unescaped secret: password = plover-Nqy5",
        "with credentials: \\\"password\\\": \\\"plover-Nqy5",
        "invalid password: \"open-secret\": authentication failed",
        "bad password: \"open-secret\":",
        "token: Summer24Secret : rejected",
        "auth: \"Summer24-pass\": denied",
        "token: Xq7-token = expired",
        "password: \\\"open-secret\\\": bad",
        "password: \"secret-key\": denied",
        "token: api_token : expired",
        "secret: \"api_key\": plover-Nqy5",
        "secret=api_key=\"open-secret\" : x",
        "secret=api_key = \"open-secret\" next",
        "secret: api_key: \"open-secret\"",
        "secret: token: hunter2hunter2 tail",
        "token: hostname: web01",
        "credentials: access_key:",
        "with secret: SIGNING_KEY = Xk9QzPm4Rt7WvB2n",
        "bad secret: oauth2_token = plover-Nqy5",
        "bad secret: s3_secret_key = plover-Nqy5",
        "password: two words",
        "secret: password: two words",
    ] {
        println!("TAB-IN {line:?}");
        println!(
            "TAB-OLD {:?}",
            kora_core::scrub_old::Scrubber::new().clean(line)
        );
        println!(
            "TAB-NEW {:?}",
            kora_core::scrub::Scrubber::new().clean(line)
        );
    }
    panic!("TAB");
}
#[test]
fn dump_corpus_changes() {
    let take = || OUT.with(|o| std::mem::take(&mut *o.borrow_mut()));
    new::corpus_digests();
    let new = take();
    old::corpus_digests();
    let old = take();
    println!("CMP lines {} {}", old.len(), new.len());
    let mut n = 0;
    for (i, (a, b)) in old.iter().zip(&new).enumerate() {
        if a != b {
            n += 1;
            if n <= 600 {
                println!("CMP {i}\nCMP-OLD {a:?}\nCMP-NEW {b:?}");
            }
        }
    }
    panic!("CMP changed {n}");
}
