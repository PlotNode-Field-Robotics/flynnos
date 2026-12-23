// Temporary: old against new over keys logged line by line by one writer.
#[allow(warnings, clippy::all)]
#[path = "tmp_old/scrub_old.rs"]
mod old;

const HIDDEN: [&str; 11] = [
    "<secret>",
    "<private-key>",
    "<cred>",
    "<jwt>",
    "<github-token>",
    "<aws-key>",
    "<slack-token>",
    "<api-key>",
    "<email>",
    "<user>",
    "<mac>",
];

/// Is every visible piece of `now` in `was`, in order?
fn within(was: &str, now: &str) -> bool {
    let (mut old, mut new) = (was.to_string(), now.to_string());
    for ph in HIDDEN {
        old = old.replace(ph, "\u{1}");
        new = new.replace(ph, "\u{2}");
    }
    let mut at = 0;
    new.split('\u{2}').all(|piece| match old[at..].find(piece) {
        Some(i) => {
            at += i + piece.len();
            true
        }
        None => false,
    })
}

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

const ORDINARY: [&str; 9] = [
    "Failed password for root from 192.0.2.1 port 22 ssh2",
    "example.service: Main process exited, code=exited, status=1/FAILURE",
    "Accepted publickey for root from 192.0.2.1 port 22 ssh2",
    "restarted",
    "request served",
    "Done",
    "key: not found",
    "loading the next part now",
    "",
];

#[test]
fn key_sequences() {
    const FRONTS: [&str; 8] = [
        "none",
        "one word",
        "three words",
        "time",
        "key=",
        "quoted",
        "json",
        "indent",
    ];
    let begin = ["-----BEGIN", " PRIV", "ATE KEY-----"].concat();
    let end = ["-----END", " PRIV", "ATE KEY-----"].concat();
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for (kind, name) in FRONTS.iter().enumerate() {
        let (mut lines, mut keys, mut differ, mut shown_key, mut shown_plain, mut new_leaves_key) =
            (0u32, 0u32, 0u32, 0u32, 0u32, 0u32);
        for seq in 0..4000usize {
            let mut n = seq;
            let mut front = |line: &str| {
                n += 1;
                match kind {
                    0 => line.to_string(),
                    1 => format!("key: {line}"),
                    2 => format!("tool wrote line {line}"),
                    3 => format!(
                        "12:{:02}:{:02} app[{}]: {line}",
                        n % 60,
                        n * 7 % 60,
                        100 + n
                    ),
                    4 => format!("key={line}"),
                    5 => format!("  \"{line}\","),
                    6 => format!("{{\"log\":\"{line}\"}}"),
                    _ => format!("    {line}"),
                }
                .trim_end()
                .to_string()
            };
            // (line, is it part of the key)
            let mut log: Vec<(String, bool)> = vec![(front(&begin), true)];
            if rng.below(3) == 0 {
                log.push((front("Proc-Type: 4,ENCRYPTED"), true));
                log.push((front("DEK-Info: AES-256-CBC,0011223344556677"), true));
                log.push((front(""), true));
            }
            for _ in 0..1 + rng.below(12) {
                let len = 64;
                log.push((front(&rng.base64(len)), true));
            }
            let short = 1 + rng.below(15);
            let pad = ["", "=", "=="][rng.below(3)];
            let last = format!("{}{pad}", rng.base64(short * 4 - pad.len()));
            log.push((front(&last), true));
            log.push((front(&end), true));
            // ordinary lines in between, never enough to end the block
            let mut at = 1;
            while at < log.len() {
                if rng.below(3) == 0 {
                    for _ in 0..1 + rng.below(3) {
                        let line = ORDINARY[rng.below(ORDINARY.len())];
                        let line = if rng.below(2) == 0 {
                            front(line)
                        } else {
                            line.to_string()
                        };
                        log.insert(at, (line, false));
                        at += 1;
                    }
                }
                at += 1;
            }
            for _ in 0..rng.below(12) {
                let line = ORDINARY[rng.below(ORDINARY.len())];
                log.push((line.to_string(), false));
            }
            let (mut a, mut b) = (old::Scrubber::new(), kora_core::scrub::Scrubber::new());
            for (line, key) in &log {
                let was = a.scrub(line).text;
                let now = b.scrub_stream("app", line).text;
                lines += 1;
                keys += u32::from(*key);
                if *key && !line.contains("-----") && !now.contains("<private-key>") {
                    new_leaves_key += 1;
                }
                if was == now {
                    continue;
                }
                differ += 1;
                if !within(&was, &now) {
                    if *key {
                        shown_key += 1;
                        if shown_key <= 3 {
                            println!("KEYSHOWN {line:?} -> {now:?}");
                        }
                    } else {
                        shown_plain += 1;
                    }
                }
            }
        }
        println!(
            "SEQ {name}: lines {lines} key {keys} differ {differ} newly-shown-key {shown_key} newly-shown-ordinary {shown_plain} key-lines-not-redacted {new_leaves_key}"
        );
    }
    panic!("temporary: print the comparison");
}
