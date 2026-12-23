// Temporary: old against new over keys behind fronts that do not match.
#[allow(warnings, clippy::all)]
#[path = "tmp_old/scrub_old.rs"]
mod old;

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
    fn base64(&mut self, len: usize) -> String {
        const SET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        (0..len).map(|_| SET[self.below(64)] as char).collect()
    }
}

/// A word (one case or a first capital) or a number, unpadded or `=`.
fn plain_shape(t: &str) -> bool {
    let core = t.trim_end_matches('=').as_bytes();
    let pad = t.len() - core.len();
    (pad == 0 && core.iter().all(u8::is_ascii_digit))
        || (pad < 2
            && core.len() <= 15
            && core.iter().all(u8::is_ascii_alphabetic)
            && (core.iter().all(u8::is_ascii_uppercase)
                || core[1..].iter().all(u8::is_ascii_lowercase)))
}

/// Any four characters of the body left in the output, the front aside.
fn shows(out: &str, body: &str, front: &str) -> bool {
    let out = out.replace("<private-key>", " ").replace("<secret>", " ");
    let core = body.trim_end_matches('=');
    if core.len() < 4 {
        return out.contains(body) && !front.contains(body);
    }
    (0..=core.len() - 4).any(|i| out.contains(&core[i..i + 4]) && !front.contains(&core[i..i + 4]))
}

#[test]
fn unmatched_fronts() {
    let begin = ["-----BEGIN", " PRIV", "ATE KEY-----"].concat();
    let end = ["-----END", " PRIV", "ATE KEY-----"].concat();
    let mut rng = Rng(0x1234_5678_9abc_def1);
    for (kind, name) in ["a word more", "text after", "glued"].iter().enumerate() {
        let wrap = |i: usize, line: &str| match kind {
            0 => format!(
                "Dec 22 10:00:{:02}{} {line}",
                i % 60,
                if i == 0 { " key:" } else { "" }
            ),
            1 => format!("{{\"log\":\"{line}\\n\",\"stream\":\"stderr\"}}"),
            _ => format!("{{\"ts\":{},\"msg\":\"{line}\"}}", 171_201 + i),
        };
        let (mut keys, mut long_shown, mut short_plain, mut short_other, mut old_shown) =
            (0u32, 0u32, 0u32, 0u32, 0u32);
        for seq in 0..4000usize {
            let mut body: Vec<String> = (0..1 + rng.below(20)).map(|_| rng.base64(64)).collect();
            let len = 4 * (1 + rng.below(15));
            let pad = ["", "=", "=="][rng.below(3)];
            body.push(format!("{}{pad}", rng.base64(len - pad.len())));
            let (mut a, mut b) = (old::Scrubber::new(), kora_core::scrub::Scrubber::new());
            a.scrub(&wrap(seq, &begin));
            b.scrub_stream("app", &wrap(0, &begin));
            for (i, part) in body.iter().enumerate() {
                let line = wrap(i + 1, part);
                let front = wrap(i + 1, "");
                let was = a.scrub(&line).text;
                let now = b.scrub_stream("app", &line).text;
                keys += 1;
                old_shown += u32::from(shows(&was, part, &front));
                if shows(&now, part, &front) {
                    if part.len() == 64 {
                        long_shown += 1;
                    } else if plain_shape(part) {
                        short_plain += 1;
                    } else {
                        short_other += 1;
                        if short_other <= 5 {
                            println!("SHOWN {line:?} -> {now:?}");
                        }
                    }
                }
            }
            b.scrub_stream("app", &wrap(body.len() + 1, &end));
        }
        println!(
            "SEQ {name}: key lines {keys} main-shows {old_shown} newly-shown long {long_shown} short-word-or-number {short_plain} short-other {short_other}"
        );
    }
    panic!("temporary: print the comparison");
}
