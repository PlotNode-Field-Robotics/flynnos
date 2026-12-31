//! FT-1913: the patterns that run over stand-in bytes hide what the patterns
//! as written hide. Both are run over every text the scrubber tests hold,
//! over made-up secrets in many shapes, and over changed copies of both.

use super::super::{SEATED, Scrubber, cut_password_values, cut_secret_values, patterns};
use super::*;

fn narrow_patterns() -> [(&'static str, &'static Pat); 11] {
    let p = patterns();
    [
        ("url_creds", &p.url_creds),
        ("url_user_pass", &p.url_user_pass),
        ("userinfo", &p.userinfo),
        ("odd_userinfo", &p.odd_userinfo),
        ("bare_userinfo", &p.bare_userinfo),
        ("key_value", &p.key_value),
        ("led_value", &p.led_value),
        ("flag_value", &p.flag_value),
        ("login_flag", &p.login_flag),
        ("carry_head", &p.carry_head),
        ("short_password", &p.short_password),
    ]
}

/// Characters that are not ASCII, of every kind a pattern may tell apart,
/// and ASCII ones that the patterns split on.
const ODD: [char; 34] = [
    'é', 'Ω', '中', '𝔸', '—', '✓', '€', '🙂', '\u{85}', '\u{a0}', '\u{1680}', '\u{2003}',
    '\u{2028}', '\u{202f}', '\u{3000}', '\u{200b}', '\u{200d}', '\u{301}', '\u{660}', '\u{ff3f}',
    '\u{17f}', '\u{212a}', '\n', '\r', '\t', '\u{b}', '\u{c}', ' ', '"', '\'', '\\', '_', ':', '@',
];

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

/// The string literals of a Rust source file, roughly: enough for a corpus.
fn literals(source: &str, out: &mut Vec<String>) {
    let mut rest = source;
    while let Some(at) = rest.find('"') {
        let hashes = rest[..at].len() - rest[..at].trim_end_matches('#').len();
        let raw = rest[..at - hashes].ends_with('r');
        let body = &rest[at + 1..];
        let mut text = String::new();
        let mut end = body.len();
        if raw {
            let close = format!("\"{}", "#".repeat(hashes));
            end = body.find(&close).unwrap_or(body.len());
            text.push_str(&body[..end]);
        } else {
            let mut chars = body.char_indices();
            while let Some((i, c)) = chars.next() {
                match c {
                    '"' => {
                        end = i;
                        break;
                    }
                    '\\' => match chars.next() {
                        Some((_, 'n')) => text.push('\n'),
                        Some((_, 't')) => text.push('\t'),
                        Some((_, 'r')) => text.push('\r'),
                        Some((_, other)) => text.push(other),
                        None => {}
                    },
                    other => text.push(other),
                }
            }
        }
        if text.len() > 3 && text.len() < 4096 {
            out.push(text);
        }
        rest = body.get(end + 1..).unwrap_or("");
    }
}

/// Made-up secrets in the shapes the rules know, and near misses. Put
/// together here, so that no scanner finds one in the source.
fn made_up() -> Vec<String> {
    let pw = ["Qm7x", "Zp2w", "Lk9"].concat();
    let token = ["ghp", "_", "a1B2c3D4e5F6g7H8"].concat();
    let shapes = [
        "https://admin:{v}@db.example.com/x",
        "redis://:{v}@cache.example.com:6379",
        "postgres://app:{v}",
        "app:{v}@db.example.com",
        "scheme://{v}@host.example.org",
        "{v}@web01.example.org",
        "password={v}",
        "pässword={v} api_key: \"{v}\"",
        "secret='{v}' token=;{v}",
        "{\"client_secret\": \\\"{v}\\\"}",
        "credentials: access_key: {v}",
        "secret=api_key=\"{v}\"",
        "--password {v} --token \"{v}\"",
        "curl -u admin:{v} https://example.com",
        "curl --user=admin:{v}",
        "mysql -p{v} db",
        "sshpass -p {v} ssh host",
        "password:\n{v}",
        "Authorization: Bearer {v}",
        "my password is {v}",
    ];
    let mut out = Vec::new();
    for value in [
        pw.as_str(),
        token.as_str(),
        "x",
        "8443/a",
        "$HOME",
        "<secret>",
    ] {
        for shape in shapes {
            let line = shape.replace("{v}", value);
            out.push(format!("é\u{a0}{line}\u{2028}tail"));
            out.push(line);
        }
    }
    // values at the limits of the bounded repeats, ASCII and not
    for n in [
        1, 5, 6, 11, 12, 15, 16, 63, 64, 127, 128, 129, 255, 256, 257, 511, 512, 513, 1023, 1024,
        1025,
    ] {
        for c in ["a", "é", "\u{a0}", "𝔸"] {
            let v = c.repeat(n);
            for line in [
                format!("password=\"{v}\""),
                format!("password='{v}' x"),
                format!("password={v} x"),
                format!("https://u:{v}@h.example.com"),
                format!("https://{v}@h.example.com"),
                format!("u:{v}@h.example.com"),
                format!("{v}password={pw}"),
                format!("-u {v}:{pw}"),
                format!("--token \"{v}\" {pw}"),
                format!("mysql -p'{v}'"),
            ] {
                out.push(line);
            }
        }
    }
    out
}

fn changed(text: &str, rng: &mut Rng) -> String {
    let mut chars: Vec<char> = text.chars().collect();
    for _ in 0..=rng.below(5) {
        let at = rng.below(chars.len() + 1);
        let odd = ODD[rng.below(ODD.len())];
        if at == chars.len() || rng.below(2) == 0 {
            chars.insert(at, odd);
        } else {
            chars[at] = odd;
        }
    }
    chars.into_iter().collect()
}

fn corpus() -> Vec<String> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files: Vec<_> = std::fs::read_dir(dir.join("tests"))
        .expect("the tests folder")
        .filter_map(|f| Some(f.ok()?.path()))
        .filter(|f| {
            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
            name.contains("scrub") && name.ends_with(".rs")
        })
        .collect();
    files.push(dir.join("src/scrub.rs"));
    files.sort();
    let mut texts = made_up();
    for file in files {
        literals(
            &std::fs::read_to_string(file).expect("a source file"),
            &mut texts,
        );
    }
    texts.sort();
    texts.dedup();
    let mut rng = Rng(0x1913_2026);
    let more: Vec<String> = texts.iter().map(|t| changed(t, &mut rng)).collect();
    texts.extend(more);
    texts
}

fn groups(found: Option<Caps>) -> Option<[Option<(usize, usize)>; GROUPS]> {
    found.map(|c| c.spans)
}

#[test]
fn a_stand_in_is_what_the_regex_crate_takes_the_character_for() {
    let space = Regex::new(r"\A\s").unwrap();
    let letter = Regex::new(r"(?i)\A[a-z]").unwrap();
    let mut folded = Vec::new();
    for c in ('\u{80}'..=char::MAX).filter(|c| !c.is_ascii()) {
        let text = c.to_string();
        assert_eq!(c.is_whitespace(), space.is_match(&text), "{c:?}");
        if letter.is_match(&text) {
            folded.push(c);
        }
    }
    assert_eq!(folded, ['\u{17f}', '\u{212a}']);
}

#[test]
fn every_pattern_over_stand_ins_finds_what_it_finds_as_written() {
    let texts = corpus();
    assert!(texts.len() > 2000, "{}", texts.len());
    for (name, pat) in narrow_patterns() {
        let Engine::Narrow { as_written, .. } = &pat.0 else {
            panic!("{name} is run as written");
        };
        for text in &texts {
            let hay = pat.on(text);
            // from the start, then from inside and behind every match
            let mut todo = vec![0];
            let step = (text.len() / 16).max(1);
            todo.extend((0..text.len()).step_by(step));
            let mut pos = 0;
            while pos <= text.len() {
                let Some(found) = as_written.find_at(text, pos) else {
                    break;
                };
                todo.extend([found.start(), found.start() + 1, found.end()]);
                pos = found.end().max(found.start() + 1);
                while pos < text.len() && !text.is_char_boundary(pos) {
                    pos += 1;
                }
            }
            for mut at in todo {
                at = at.min(text.len());
                while !text.is_char_boundary(at) {
                    at += 1;
                }
                let want = as_written.captures_at(text, at).map(|c| {
                    let mut spans = [None; GROUPS];
                    fill(&mut spans, &c);
                    spans
                });
                assert_eq!(
                    groups(hay.captures_at(at)),
                    want,
                    "{name} at {at}: {text:?}"
                );
            }
        }
    }
}

#[test]
fn the_scrubber_says_the_same_with_the_patterns_as_written() {
    SEATED.set(true);
    let texts = corpus();
    let run = |as_written: bool| {
        AS_WRITTEN.set(as_written);
        let mut lines = Scrubber::new();
        let out: Vec<_> = texts
            .iter()
            .map(|t| {
                (
                    Scrubber::new().scrub(t),
                    lines.scrub(t),
                    cut_secret_values(t),
                    cut_password_values(t),
                )
            })
            .collect();
        AS_WRITTEN.set(false);
        out
    };
    let (old, new) = (run(true), run(false));
    for ((old, new), text) in old.iter().zip(&new).zip(&texts) {
        assert_eq!(new, old, "{text:?}");
    }
}

#[test]
fn regression_1913_a_long_line_of_secret_keys_is_linear_work() {
    // characters made into bytes for one line: a few times its length at
    // most, never the length once per key. The inner function, so that the
    // work is on this thread, where it is counted.
    let made = |part: &str, len: usize| {
        let line = part.repeat(len / part.len());
        super::MAPPED.set(0);
        std::hint::black_box(super::super::cut_secret_values_here(&line));
        super::MAPPED.get()
    };
    for part in ["auth=é ", "password=synthetic1 é ", "auth=api_key=é \"é\" "] {
        let len = 16 << 10;
        let n = made(part, len);
        assert!(n <= 16 * len, "{part}: {n} for a line of {len}");
    }
}
