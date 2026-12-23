//! TEMPORARY: what the `contexts` family reads now against main. Removed
//! before merge.
#![allow(dead_code, unused, clippy::all)]

#[path = "zz_tmp/old_scrub.rs"]
mod old_scrub;
use kora_core::scrub as new_scrub;

mod run_old {
    use super::old_scrub::Scrubber;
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

    const UPDIG: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

    const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

    const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    const B64U: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

    fn tok(rng: &mut Rng, alpha: &[u8], n: usize) -> String {
        (0..n)
            .map(|_| char::from(alpha[rng.below(alpha.len())]))
            .collect()
    }

    fn contexts(h: &mut u64) {
        let mut rng = Rng(0x00CC_77CC);
        // Names, tokens and values in contexts that reach every rule: multi-byte
        // characters before, in and after, labels, urls and flags.
        let marks = [
            "",
            "\u{20AC}",
            "\u{00e9}",
            "\u{212A}",
            "\u{017F}",
            "\u{1F600}",
        ];
        for m in marks {
            for n in [
                5usize, 8, 12, 16, 19, 20, 21, 31, 32, 33, 39, 40, 41, 43, 44, 45, 64,
            ] {
                for alpha in [UPDIG, ALNUM, B64, B64U] {
                    let t = tok(&mut rng, alpha, n);
                    for pre in [
                        "",
                        "token=",
                        "password: ",
                        "x=",
                        "peer ",
                        "commit ",
                        "request_id=",
                        "https://",
                        "https://u:",
                        "-p",
                        "--password ",
                        "aws ",
                        "id=",
                        "sha256:",
                        "Authorization: Bearer ",
                        "mysql -p",
                    ] {
                        let post = if pre.ends_with(':') && pre.starts_with("https") {
                            "@host.example/x"
                        } else {
                            " end"
                        };
                        session(h, &[format!("{m}{pre}{t}{m}{post}")]);
                    }
                }
            }
        }
        // Long values: the cap of 256 bytes from both sides.
        for n in [254usize, 255, 256, 257, 258, 300, 1030] {
            let t = tok(&mut rng, ALNUM, n);
            for pre in [
                "password=",
                "token: ",
                "password ",
                "api key ",
                "-p",
                "secret=\"",
                "x=",
            ] {
                for post in ["", " tail", "\"x y", "\u{20AC}", ";z"] {
                    session(h, &[format!("{pre}{t}{post}")]);
                }
            }
        }
        // Multi-byte values that put the cap inside a character.
        for euros in 80..=90usize {
            for tail in ["pass", "passw", "password=hunter22xyz", "x"] {
                session(
                    h,
                    &[
                        format!("x={}{tail}", "\u{20AC}".repeat(euros)),
                        format!("x={}pass{tail}", "\u{00e9}".repeat(euros)),
                    ],
                );
            }
        }
        // Names at the edges of the name pattern.
        for n in [1usize, 2, 126, 127, 128, 129, 130, 200] {
            for tail in ["token", "Token", "_token", "x-api-key", "password"] {
                let name = "a".repeat(n);
                session(
                    h,
                    &[
                        format!("{name}{tail}=Zq7vK2mT4xPw9R"),
                        format!("{name}_{tail}: Zq7vK2mT4xPw9R"),
                    ],
                );
            }
        }
        // Addresses and the placeholders for them.
        for l in [
            "::1.2.3.4",
            "::ffff:192.0.2.1",
            "a::1.2.3.4",
            "1::2",
            "fe80::",
            "fe80::1%eth0",
            "::",
            "d::f",
            "std::fmt",
            "1:2:3:4:5:6:7:8",
            "::1:2:3:4:5:6:7",
            "001.002.003.004 and 1.2.3.4",
            "256.1.1.1 and 1.2.3.999",
        ] {
            session(
                h,
                &[format!("x {l} y"), format!("{l}:"), format!("[{l}]:80")],
            );
        }
    }

    thread_local!(pub static OUT: std::cell::RefCell<Vec<(String, String)>> = const { std::cell::RefCell::new(Vec::new()) });

    fn session(_h: &mut u64, lines: &[String]) {
        let mut s = Scrubber::new();
        for l in lines {
            let r = s.scrub(l);
            OUT.with(|o| {
                o.borrow_mut()
                    .push((l.clone(), format!("{} {:?}", r.text, r.redactions.counts)))
            });
        }
    }

    pub fn run() -> Vec<(String, String)> {
        contexts(&mut 0);
        OUT.with(|o| o.take())
    }
}
mod run_new {
    use super::new_scrub::Scrubber;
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

    const UPDIG: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

    const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

    const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    const B64U: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

    fn tok(rng: &mut Rng, alpha: &[u8], n: usize) -> String {
        (0..n)
            .map(|_| char::from(alpha[rng.below(alpha.len())]))
            .collect()
    }

    fn contexts(h: &mut u64) {
        let mut rng = Rng(0x00CC_77CC);
        // Names, tokens and values in contexts that reach every rule: multi-byte
        // characters before, in and after, labels, urls and flags.
        let marks = [
            "",
            "\u{20AC}",
            "\u{00e9}",
            "\u{212A}",
            "\u{017F}",
            "\u{1F600}",
        ];
        for m in marks {
            for n in [
                5usize, 8, 12, 16, 19, 20, 21, 31, 32, 33, 39, 40, 41, 43, 44, 45, 64,
            ] {
                for alpha in [UPDIG, ALNUM, B64, B64U] {
                    let t = tok(&mut rng, alpha, n);
                    for pre in [
                        "",
                        "token=",
                        "password: ",
                        "x=",
                        "peer ",
                        "commit ",
                        "request_id=",
                        "https://",
                        "https://u:",
                        "-p",
                        "--password ",
                        "aws ",
                        "id=",
                        "sha256:",
                        "Authorization: Bearer ",
                        "mysql -p",
                    ] {
                        let post = if pre.ends_with(':') && pre.starts_with("https") {
                            "@host.example/x"
                        } else {
                            " end"
                        };
                        session(h, &[format!("{m}{pre}{t}{m}{post}")]);
                    }
                }
            }
        }
        // Long values: the cap of 256 bytes from both sides.
        for n in [254usize, 255, 256, 257, 258, 300, 1030] {
            let t = tok(&mut rng, ALNUM, n);
            for pre in [
                "password=",
                "token: ",
                "password ",
                "api key ",
                "-p",
                "secret=\"",
                "x=",
            ] {
                for post in ["", " tail", "\"x y", "\u{20AC}", ";z"] {
                    session(h, &[format!("{pre}{t}{post}")]);
                }
            }
        }
        // Multi-byte values that put the cap inside a character.
        for euros in 80..=90usize {
            for tail in ["pass", "passw", "password=hunter22xyz", "x"] {
                session(
                    h,
                    &[
                        format!("x={}{tail}", "\u{20AC}".repeat(euros)),
                        format!("x={}pass{tail}", "\u{00e9}".repeat(euros)),
                    ],
                );
            }
        }
        // Names at the edges of the name pattern.
        for n in [1usize, 2, 126, 127, 128, 129, 130, 200] {
            for tail in ["token", "Token", "_token", "x-api-key", "password"] {
                let name = "a".repeat(n);
                session(
                    h,
                    &[
                        format!("{name}{tail}=Zq7vK2mT4xPw9R"),
                        format!("{name}_{tail}: Zq7vK2mT4xPw9R"),
                    ],
                );
            }
        }
        // Addresses and the placeholders for them.
        for l in [
            "::1.2.3.4",
            "::ffff:192.0.2.1",
            "a::1.2.3.4",
            "1::2",
            "fe80::",
            "fe80::1%eth0",
            "::",
            "d::f",
            "std::fmt",
            "1:2:3:4:5:6:7:8",
            "::1:2:3:4:5:6:7",
            "001.002.003.004 and 1.2.3.4",
            "256.1.1.1 and 1.2.3.999",
        ] {
            session(
                h,
                &[format!("x {l} y"), format!("{l}:"), format!("[{l}]:80")],
            );
        }
    }

    thread_local!(pub static OUT: std::cell::RefCell<Vec<(String, String)>> = const { std::cell::RefCell::new(Vec::new()) });

    fn session(_h: &mut u64, lines: &[String]) {
        let mut s = Scrubber::new();
        for l in lines {
            let r = s.scrub(l);
            OUT.with(|o| {
                o.borrow_mut()
                    .push((l.clone(), format!("{} {:?}", r.text, r.redactions.counts)))
            });
        }
    }

    pub fn run() -> Vec<(String, String)> {
        contexts(&mut 0);
        OUT.with(|o| o.take())
    }
}

#[test]
fn zz_print_what_moved() {
    let (old, new) = (run_old::run(), run_new::run());
    println!("ZZ counts {} {}", old.len(), new.len());
    let mut moved = 0;
    for ((line, a), (_, b)) in old.iter().zip(&new) {
        if a != b {
            moved += 1;
            if moved <= 600 {
                println!("ZZ {line:?}\nZZ- {a:?}\nZZ+ {b:?}");
            }
        }
    }
    panic!("ZZ moved {moved}");
}
