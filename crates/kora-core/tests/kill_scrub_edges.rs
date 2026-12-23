//! Boundary tests for the scrubber (FT-1170, second pass).
//!
//! Each case in `edges` is built for one surviving mutant of `scrub.rs`:
//! the comment names the line it guards. Cases that must come out one way
//! are exact; the three families at the end (`join_chain`, `line_ends`,
//! `encoded_secrets`) are swept with a fixed seed and compared by digest,
//! because the point of those is to put inputs on both sides of every
//! length limit at once. All data is synthetic and built at run time.

use kora_core::scrub::{ScrubConfig, Scrubber, looks_secret};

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

const UPDIG: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const B64U: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn tok(rng: &mut Rng, alpha: &[u8], n: usize) -> String {
    (0..n)
        .map(|_| char::from(alpha[rng.below(alpha.len())]))
        .collect()
}

#[path = "tmp_old/compare.rs"]
mod compare;
#[allow(warnings, clippy::all)]
#[path = "tmp_old/scrub_old.rs"]
mod old;

fn fnv(h: &mut u64, s: &str) {
    for b in s.bytes() {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
}

/// Run `lines` through one scrubber; fold every output into `h`.
fn session(h: &mut u64, lines: &[String]) -> Vec<String> {
    let mut s = Scrubber::new();
    let mut before = old::Scrubber::new();
    let mut outs = Vec::new();
    for l in lines {
        let r = s.scrub(l);
        compare::compare(l, &before.scrub(l).text, &r.text, true);
        fnv(h, &r.text);
        fnv(h, &format!("{:?}\n", r.redactions.counts));
        outs.push(r.text);
    }
    outs
}

fn sess(lines: &[&str]) -> Vec<String> {
    let mut s = Scrubber::new();
    lines.iter().map(|l| s.clean(l)).collect()
}

fn one(line: &str) -> String {
    Scrubber::new().clean(line)
}

fn b64(data: &[u8], url: bool, pad: bool) -> String {
    let tab = if url { B64U } else { B64 };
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

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

fn pct(s: &str) -> String {
    s.bytes().map(|b| format!("%{b:02X}")).collect()
}

#[derive(Default)]
struct Check {
    fails: Vec<String>,
}

impl Check {
    fn eq(&mut self, name: &str, got: &str, want: &str) {
        if got != want {
            self.fails
                .push(format!("{name}\n   got:  {got:?}\n   want: {want:?}"));
        }
    }
    fn has(&mut self, name: &str, got: &str, needle: &str) {
        if !got.contains(needle) {
            self.fails
                .push(format!("{name}\n   got: {got:?}\n   lacks: {needle:?}"));
        }
    }
    fn lacks(&mut self, name: &str, got: &str, needle: &str) {
        if got.contains(needle) {
            self.fails
                .push(format!("{name}\n   got: {got:?}\n   holds: {needle:?}"));
        }
    }
    fn done(self) {
        assert!(self.fails.is_empty(), "\n{}", self.fails.join("\n"));
    }
}

const SHA40: &str = "b3f8a472829173df4ea92168ec4eb2d7775a2dff";
const HEX32: &str = "6261893c930b99b6b2cd09009030b4e0";
const WG: &str = "wbxYc55q5qUauhY3YStyfIoZuC/cBc2PGO9E6KUYpG8=";

// -------------------------------------------------------------------- edges

#[test]
fn edges() {
    let mut c = Check::default();

    // scrub_bytes: the byte after the cut must be looked at, not the one two
    // on (the cut falls inside `1234567` + `8`).
    {
        let mut s = Scrubber::with_config(ScrubConfig {
            max_bytes: 10,
            ..ScrubConfig::default()
        });
        c.eq(
            "cap: cut inside a token whose next byte is a blank two on",
            &s.scrub("xx 12345678 rest").text,
            "xx <secret> [truncated 6 bytes]",
        );
    }

    // carry (1176): a line cut by the cap does not hand its end to the next.
    {
        let mut s = Scrubber::with_config(ScrubConfig {
            max_bytes: 12,
            ..ScrubConfig::default()
        });
        let a = s.scrub("password=Zq7vK2mT4xPw9R");
        c.eq("cut line count", &a.truncated_bytes.to_string(), "11");
        c.eq(
            "next line after a cut line stays",
            &s.scrub("Zq7vK2mT4xP").text,
            "Zq7vK2mT4xP",
        );
    }

    // join (672, 680, 681, 683): a split secret over lines.
    {
        let o = sess(&["id AKIAZQ7VK2", "MT4XPW ok 12", "ABCDEFGHIJ rest"]);
        c.eq("join 1", &o[0], "id <secret>");
        c.eq("join 2", &o[1], "<secret> ok 12");
        c.eq(
            "join 3: a line that is not one token ends the chain",
            &o[2],
            "ABCDEFGHIJ rest",
        );
        let o = sess(&["id AKIAZ7Q2", "K2MT", "4XPW", "9RBN", "Z2Z2", "Q3Q3"]);
        c.eq("chain 1", &o[0], "id <secret>");
        c.eq("chain 2", &o[1], "<secret>");
        c.eq("chain 3", &o[2], "<secret>");
        c.eq("chain 4", &o[3], "<secret>");
        c.eq("chain 5: three lines is the most", &o[4], "Z2Z2");
        let o = sess(&[
            "id AKIAZQ7VK2MT4XPW9R",
            "B1C2D3E4F5G6H7J8K9",
            "ZQ7VK2MT rest",
        ]);
        c.eq("long chain 2", &o[1], "<secret>");
        c.eq(
            "long chain 3: the two tails add up under the cap",
            &o[2],
            "<secret> rest",
        );
    }

    // join (2067): a head that starts with a slash continues nothing.
    {
        let o = sess(&["token AKIAZQ7VK2", "/MT4XPW9RBNZQ7VK2 end"]);
        c.eq("slash head", &o[1], "/MT4XPW9RBNZQ7VK2 end");
    }

    // join (2074): an id that starts at the head is the head's own.
    {
        let o = sess(&[
            "key Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5Ao",
            "AKIAZQ7VK2MT4XPW9RBN rest",
        ]);
        c.eq("secret then id", &o[1], "<aws-key> rest");
    }

    // join (2103): the head with digits only still reads as a rest.
    {
        let o = sess(&["key Zq7vK2mT4xPwRb", "mt4xpw9rbn z"]);
        c.eq("digit rest", &o[1], "<secret> z");
    }

    // aws context carried over (815, 816) and the bare key rules (862-870).
    {
        let word = "configurationmanagerservicehandler";
        let with_ctx = |line: &str| sess(&["aws notes", line]).remove(1);
        c.eq(
            "aws ctx carried",
            &with_ctx(&format!("value {word}123456 end")),
            "value <secret> end",
        );
        c.eq(
            "no ctx",
            &one(&format!("value {word}123456 end")),
            &format!("value {word}123456 end"),
        );
        c.eq(
            "slash only",
            &with_ctx(&format!("value {word}/abcde end")),
            "value <secret> end",
        );
        c.eq(
            "plus only",
            &with_ctx(&format!("value {word}abc+de end")),
            "value <secret> end",
        );
        let letters = "abcdefghijklmnopqrstuvwxyzabcdefghijklmn";
        c.eq(
            "letters only",
            &with_ctx(&format!("value {letters} end")),
            &format!("value {letters} end"),
        );
        let digits = "1234567890123456789012345678901234567890";
        c.eq(
            "digits only",
            &with_ctx(&format!("value {digits} end")),
            &format!("value {digits} end"),
        );
        c.eq(
            "edge before",
            &with_ctx(&format!("value _{word}/12345 end")),
            &format!("value _{word}/12345 end"),
        );
        c.eq(
            "edge after",
            &with_ctx(&format!("value {word}/12345x end")),
            &format!("value {word}/12345x end"),
        );
        c.eq(
            "dash before",
            &with_ctx(&format!("value -{word}/12345 end")),
            &format!("value -{word}/12345 end"),
        );
    }

    // aws key ids (835, 847).
    {
        let cons = "BCDFGHJKLMNPQRSTVWXZ".repeat(15);
        c.eq(
            "long id with digits only at the very end",
            &one(&format!("x AKIA{cons}123")),
            "x <aws-key>",
        );
        c.eq(
            "id followed by token characters",
            &one("key AKIAZQ7VK2MT4XPW9RBNQ2_-abc more"),
            "key <aws-key> more",
        );
    }

    // key = value (927, 1283, 1285, 935).
    {
        c.eq(
            "a bare value that ends at a quote and names the next pair",
            &one("x=password\"=Zq7vK2mT4xPw"),
            "x=password\"=<secret>",
        );
        let euro = "\u{20AC}".repeat(84);
        c.eq(
            "a cut value that straddles a multi-byte character",
            &one(&format!("x={euro}password=hunter22xyz")),
            &format!("x={euro}password=<secret>"),
        );
    }

    // prose values longer than the pattern cap (1009, 1012).
    {
        let mut rng = Rng(11);
        let long = tok(&mut rng, ALNUM, 300);
        c.eq(
            "long prose value with a delimiter",
            &one(&format!("password {long} tail")),
            "password <secret> tail",
        );
        c.eq(
            "long prose value to the end",
            &one(&format!("password {long}")),
            "password <secret>",
        );
    }

    // value_end (1266): a long closed quote ends at its quote.
    {
        let mut rng = Rng(12);
        let long = tok(&mut rng, ALNUM, 300);
        c.eq(
            "closed long quote",
            &one(&format!("password=\"{long}\"xyz def")),
            "password=\"<secret>\"xyz def",
        );
    }

    // closed_quote and unquote (1299, 1305).
    {
        c.eq("empty quotes", &one("token=\"\""), "token=\"<secret>\"");
        c.eq(
            "a lone escaped quote",
            &one("password=\\\""),
            "password=\\\"<secret>",
        );
        c.eq(
            "placeholder in quotes",
            &one("token=\"<secret>\""),
            "token=\"<secret>\"",
        );
        c.eq(
            "placeholder in single quotes",
            &one("password='<secret>'"),
            "password='<secret>'",
        );
    }

    // name_parts (1373-1380).
    for (name, label) in [
        ("dbAuth", "lower then capital"),
        ("db2Auth", "digit then capital"),
        ("HTTPAuth", "capitals then word"),
        ("userPwd", "camel pwd"),
        ("mainCookie", "camel cookie"),
    ] {
        c.eq(
            &format!("name {name} ({label})"),
            &one(&format!("{name}=hunter2x")),
            &format!("{name}=<secret>"),
        );
    }

    // The plain value is kept by every other rule, so only the name decides
    // (1373-1380 above). A name that is not secret keeps it, and a secret
    // name hiding in the tail of one is not found by backing up (927, 1283,
    // 1285).
    c.eq(
        "pwd inside a name",
        &one("xpwd=hunter2x tail"),
        "xpwd=hunter2x tail",
    );
    c.eq(
        "pwd inside a name at the end",
        &one("xpwd=hunter2x"),
        "xpwd=hunter2x",
    );
    c.eq(
        "quoted name, then a separator (FT-1235: now cut)",
        &one("x=\"password\" = hunter2x"),
        "x=\"password\" = <secret>",
    );

    // A value cut at the cap with the restart point inside a two-byte
    // character (935): the scan must step to the next character.
    {
        let value = format!("{}{}{}", "A".repeat(155), "\u{e9}".repeat(100), "A");
        let out = one(&format!("x={value}Ztail"));
        c.has("cut inside a character", &out, "Ztail");
    }

    // Quoted placeholders are not redactions (1305): nothing is counted.
    for line in [
        "token=\"<secret>\"",
        "password='<secret>'",
        "token=\\\"<secret>\\\"",
    ] {
        let r = Scrubber::new().scrub(line);
        c.eq(&format!("placeholder {line}"), &r.text, line);
        c.eq(
            &format!("placeholder count {line}"),
            &r.redactions.total().to_string(),
            "0",
        );
    }

    // A look-alike letter that three layers of percent-encoding hide: the
    // whole-line fold gets one level less than the runs (707), and the run
    // fold must happen on the last layer (1890).
    {
        let t = "A1b2C3d4E5f6G7h8I9j0";
        let mut layers = vec![format!("\u{ff47}hp_{t}")];
        for i in 0..3 {
            layers.push(pct(&layers[i]));
        }
        c.eq(
            "look-alike under three layers",
            &one(&format!("\u{ff41}\u{ff42} {} end", layers[3])),
            "\u{ff41}\u{ff42} <github-token> end",
        );
        c.eq(
            "look-alike under three layers, ascii line",
            &one(&format!("tok {} end", layers[3])),
            "tok <github-token> end",
        );
    }

    // A replaced match is followed straight away by the next one (501): the
    // second scheme must not lose its first letter.
    {
        let out = one("http://a:b@ftp://c:d@host");
        c.lacks("first credential", &out, "a:b");
        c.lacks("second credential", &out, "c:d");
        c.has("both schemes stay", &out, "ftp://");
    }

    // plausible_ipv6 (1424), port_path (788, 1239), prose (1995), -p (2145).
    c.eq("v4 in v6", &one("see ::1.2.3.4 end"), "see <ip6:1> end");
    c.lacks(
        "port and path in userinfo",
        &one("see user:8443/apipath@host.example.org end"),
        "<cred>",
    );
    c.lacks(
        "port and path in a url",
        &one("https://host.example:8443/api@x.example end"),
        "<cred>",
    );
    c.eq(
        "prose value that is a url",
        &one("password https://repo.example/v2/x end"),
        "password https://repo.example/v2/x end",
    );
    c.eq("-p of six", &one("run -pAb1xyz now"), "run -p<secret> now");

    // unlabelled hex after a word that only looks like a label (1587).
    for label in ["arrived at", "now there", "at", "now"] {
        let out = one(&format!("{label} {SHA40}"));
        c.lacks(&format!("sha after {label:?}"), &out, SHA40);
    }
    c.eq(
        "head is now at",
        &one(&format!("HEAD is now at {SHA40} msg")),
        &format!("HEAD is now at {SHA40} msg"),
    );

    // dashless uuid labels (1605, 1606).
    for label in [
        "BUILD_ID=",
        "BUILD-ID: ",
        "buildId=",
        "build_id=",
        "build-id=",
    ] {
        let line = format!("{label}{HEX32}");
        c.eq(&format!("label {label}"), &one(&line), &line);
    }

    // wireguard keys (1624).
    {
        let dash = WG.replacen('Y', "-", 1);
        let plus = WG.replacen('Y', "+", 1);
        c.lacks("wg key with a dash", &one(&format!("peer {dash}")), &dash);
        c.eq(
            "wg key with a plus",
            &one(&format!("peer {plus}")),
            &format!("peer {plus}"),
        );
        c.eq("wg key", &one(&format!("peer {WG}")), &format!("peer {WG}"));
    }

    // path_like with dashed word segments (1768).
    {
        let mut rng = Rng(13);
        let r = tok(&mut rng, ALNUM, 50);
        c.eq(
            "path with dashed segments",
            &one(&format!("/srv/my-cache-dir/data-store-x/{r}")),
            "/srv/my-cache-dir/data-store-x/<secret>",
        );
    }

    // tail_run (2013, 2017): three padding characters stop the run.
    // A key id of 11 characters after the prefix is an id too (FT-1232: the
    // prefix and ten or more characters), so both forms read `<aws-key>`.
    c.eq("three equals", &one("x AKIAZQ7VK2MT4XP==="), "x <aws-key>");
    c.eq("two equals", &one("x AKIAZQ7VK2MT4XP=="), "x <aws-key>");

    // an unescaped backslash-u that is not an escape, at the start (1914).
    c.eq("bad escape first", &one("\\uZZZZ rest"), "\\uZZZZ rest");
    c.eq("bad escape later", &one("ab\\uZZ rest"), "ab\\uZZ rest");
    c.eq("surrogate escape", &one("\\uD800 rest"), "\\uD800 rest");

    // folding after an unescape (1890): the escape makes the look-alike.
    {
        let t = "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r";
        c.eq(
            "json escape folds",
            &one(&format!("tok ghp_{t}\\u0430 end")),
            "tok <github-token> end",
        );
        c.eq(
            "percent escape folds",
            &one(&format!("tok ghp_{t}%D0%B0 end")),
            "tok <github-token> end",
        );
    }

    // a token that reads as an identifier without its first letter (1131).
    c.eq(
        "token starting n, no backslash",
        &one("id na1b2c3d4e5a1b2c3d4e5 end"),
        "id na1b2c3d4e5a1b2c3d4e5 end",
    );

    // decode depth (693): three layers are read, four are not.
    {
        let plain = "password=hunter22xyz";
        let mut layers = vec![plain.to_string()];
        for i in 0..4 {
            layers.push(pct(&layers[i]));
        }
        c.eq(
            "three layers",
            &one(&format!("msg {} end", layers[3])),
            "msg password=<secret> end",
        );
        c.eq(
            "four layers stay",
            &one(&format!("msg {} end", layers[4])),
            &format!("msg {} end", layers[4]),
        );
    }

    // the Kelvin sign is a letter to the url pattern and three bytes long: a
    // rejected match that starts on it must still move on.
    {
        let out = one("\u{212A}ttp://host.example:8443/api@x.example end");
        c.has("kelvin url", &out, "end");
        let out = one("\u{212A}ey=Zq7vK2mT4xPw end");
        c.has("kelvin key", &out, "end");
    }

    c.done();
}

// ------------------------------------------------------- decoded secrets

#[test]
fn encoded_secrets() {
    let mut c = Check::default();
    let mut found = [false; 4];
    let mut texts: Vec<(String, bool)> = Vec::new();
    for k in 4..=41usize {
        for key in ["token=", "password=", "auth="] {
            texts.push((format!("{key}{}", "a".repeat(k)), true));
        }
        texts.push((format!("token={}\nok", "a".repeat(k)), true));
        texts.push((format!("bob:{}1{}", "a".repeat(k), "a".repeat(5)), true));
        texts.push((format!("bob:{}", "a".repeat(k + 6)), false));
        texts.push((format!("bob:{}", "1".repeat(k + 6)), false));
        texts.push((format!("token={}\u{1}x", "a".repeat(k)), false));
    }
    // Text with characters that put `+`, `/`, `-` and `_` into the base64.
    let mut extra = Vec::new();
    for cp in 0x00A1u32..0x0500 {
        if let Some(ch) = char::from_u32(cp) {
            extra.push(format!("token=aaaaaaaa{ch}{ch}"));
        }
    }
    for t in extra {
        texts.push((t, true));
    }
    let mut tested = 0usize;
    let mut digest = 0xcbf2_9ce4_8422_2325u64;
    for (text, positive) in &texts {
        let bytes = text.as_bytes();
        let mut forms = vec![
            b64(bytes, false, true),
            b64(bytes, false, false),
            b64(bytes, true, false),
        ];
        let nopad = b64(bytes, false, false);
        if nopad.len().is_multiple_of(4) {
            // One character too many: not base64 at all.
            for extra in ["A", "Q"] {
                let t = format!("{nopad}{extra}");
                let line = format!("msg {t} end");
                if t.trim_end_matches('=').len() >= 20 && !looks_secret(&t) {
                    c.eq(&format!("len%4==1 {t}"), &one(&line), &line);
                }
            }
        }
        if bytes.len() <= 15 {
            forms.push(hex(bytes));
        }
        for f in forms {
            if f.trim_end_matches('=').len() < 20 || looks_secret(&f) {
                continue;
            }
            tested += 1;
            if f.contains('+') {
                found[0] = true;
            }
            if f.contains('/') {
                found[1] = true;
            }
            if f.contains('-') {
                found[2] = true;
            }
            if f.contains('_') {
                found[3] = true;
            }
            let line = format!("msg {f} end");
            let out = one(&line);
            fnv(&mut digest, &out);
            if *positive {
                c.has(&format!("hidden in {f}"), &out, "<secret>");
                c.lacks(&format!("hidden in {f}"), &out, &f);
            } else {
                c.eq(&format!("not a secret {f}"), &out, &line);
            }
        }
    }
    assert!(tested > 400, "only {tested} tokens tried");
    assert!(found.iter().all(|f| *f), "alphabet coverage {found:?}");

    // Short hex in a url is a name, not a secret: length 16 and 18.
    for t in ["token=aa", "token=aaa"] {
        let h = hex(t.as_bytes());
        let out = one(&format!("https://{h}@host.example/x end"));
        c.lacks(&format!("short hex {h}"), &out, "<secret>");
    }
    c.done();
}

// ------------------------------------------------------------ the families

fn join_chain(h: &mut u64) {
    let mut rng = Rng(0x00AA_55AA);
    // A key id cut at the end of a line and continued over whole-token
    // lines of many lengths, so that every limit of the join (3 lines, 256
    // bytes, 128-byte tails) is crossed from both sides.
    for first in [
        4usize, 8, 12, 16, 17, 18, 19, 64, 100, 124, 125, 126, 127, 128, 129, 130,
    ] {
        for mid in [
            1usize, 2, 3, 4, 8, 16, 40, 100, 116, 117, 118, 127, 128, 129, 130, 200,
        ] {
            for lines in 2..=5usize {
                let mut v = vec![format!("id AKIA{}", tok(&mut rng, UPDIG, first))];
                for _ in 1..lines {
                    v.push(tok(&mut rng, UPDIG, mid));
                }
                v.push("ZQ7VK2MT rest".to_string());
                v.push("AB12 more".to_string());
                session(h, &v);
            }
        }
    }
    // Random tails continued by tokens of the same kind.
    for first in [11usize, 12, 13, 19, 31, 63, 64, 65] {
        for mid in [1usize, 5, 20, 64] {
            let mut v = vec![format!("key {}", tok(&mut rng, ALNUM, first))];
            v.push(tok(&mut rng, ALNUM, mid));
            v.push(tok(&mut rng, ALNUM, mid));
            v.push("Xy7 tail".to_string());
            session(h, &v);
        }
    }
}

fn line_ends(h: &mut u64) {
    let mut rng = Rng(0x00BB_66BB);
    // The end of a line: a run of every length from 1 to 135, with 0 to 4
    // padding characters, in three alphabets and behind a key id prefix.
    for n in 1..=135usize {
        for pad in 0..=4usize {
            for alpha in [UPDIG, ALNUM, B64] {
                let t = tok(&mut rng, alpha, n);
                let line = format!("x {t}{}", "=".repeat(pad));
                session(h, &[line, "next Zq7vK2mT4x".to_string()]);
            }
            let line = format!("x AKIA{}{}", tok(&mut rng, UPDIG, n), "=".repeat(pad));
            session(h, &[line, "MT4XPW9RBN end".to_string()]);
        }
    }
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

fn classes(h: &mut u64) {
    // looks_secret on words glued to random noise of every kind: the
    // thresholds of the word and class-change measures are crossed.
    let mut rng = Rng(0x00DD_88DD);
    let words = [
        "Handler",
        "Configuration",
        "Service",
        "Temperature",
        "deployment",
        "Example",
        "Loader",
    ];
    let noise: &[&[u8]] = &[
        b"Q/Z+X/K+L/M+N/P+R/S+",
        b"1/2+3/4+5/6+7/8+9/",
        b"Q2Z7X3K9L4M8N5P1R6S0",
        b"qzxklmnprs",
        b"QZXKLMNPRS",
    ];
    for _ in 0..40_000 {
        let nw = 1 + rng.below(3);
        let mut t = String::new();
        for _ in 0..nw {
            t.push_str(words[rng.below(words.len())]);
            if rng.below(2) == 0 {
                t.push_str(&rng.below(100).to_string());
            }
        }
        let nz = noise[rng.below(noise.len())];
        let take = 4 + rng.below(nz.len() - 3);
        let mut chars: Vec<char> = nz[..take].iter().map(|b| char::from(*b)).collect();
        for i in (1..chars.len()).rev() {
            let j = rng.below(i + 1);
            chars.swap(i, j);
        }
        t.extend(chars);
        if rng.below(3) == 0 {
            let k = rng.below(12);
            t.push_str(&tok(&mut rng, ALNUM, k));
        }
        let r = looks_secret(&t);
        fnv(h, &format!("{t} {r}\n"));
    }
}

fn dashed(h: &mut u64) {
    let mut rng = Rng(0x00EE_99EE);
    for parts in 1..=7usize {
        for len in [1usize, 2, 3, 5, 8, 10, 11, 12, 19, 20, 21] {
            for sep in ["-", "_", "-_"] {
                let t = (0..parts)
                    .map(|_| tok(&mut rng, b"abcdefghijklmnopqrstuvwxyz0123456789", len))
                    .collect::<Vec<_>>()
                    .join(sep);
                fnv(h, &format!("{t} {}\n", looks_secret(&t)));
            }
        }
    }
}

#[test]
fn families() {
    let start = 0xcbf2_9ce4_8422_2325u64;
    let (mut a, mut b, mut c, mut d, mut e) = (start, start, start, start, start);
    join_chain(&mut a);
    line_ends(&mut b);
    contexts(&mut c);
    classes(&mut d);
    dashed(&mut e);
    let got = [a, b, c, d, e];
    // Blessed from a run at the time of FT-1170. The first two were re-blessed
    // for FT-1232: a key id cut short, with ten or more characters after
    // `AKIA`, now reads `<aws-key>` (see the PR). The third was re-blessed for
    // FT-1292: `secret="` and a long value with no closing quote now takes
    // the rest of the line, and again for PR 853: a bearer or basic value now
    // ends at white space, a quote or a delimiter, not at the first character
    // outside base64. Only 64 contexts moved, all `\u{e9}Authorization: Bearer
    // <token>\u{e9} end`: the glued letter used to stay behind `<secret>`
    // and now goes with it (pinned in `scrub_forge_leaks_r5.rs`). The first
    // four were re-blessed for FT-1338 to FT-1352; 53 texts changed, each
    // compared with the old output (the old visible text is always a superset
    // of the new, nothing became visible): (1) bare 40+ character tokens with
    // 4.6 bits and a class change at 30% now go (FT-1340, FT-1351), which is
    // what moves `join_chain`, `line_ends` and `classes` (about 1700 of its
    // synthetic word-and-noise tokens flip from identifier to secret, all in
    // that direction); (2) a 6+ character password after `--password` with a
    // glued euro sign (`\u{20ac}--password G5EZW\u{20ac} end`) now goes
    // (a password cue needs 6, not 8, FT-1338); (3) a long run split over
    // two lines joins as before, the carry judge being the narrow one so the
    // wide judge cannot keep the next line visible; (4) a few 4 to 8 character
    // upper-case-and-digit lines (`ZQ7VK2MT rest`, `FA8K`) that follow a long
    // token and join with it now read `<secret>`. `dashed` did not move. All five were re-blessed again for FT-1337, FT-1386,
    // FT-1406 (the new random-token rule, see `near_random`): 2182 of the checks of
    // `looks_secret` here went from false to true and none from true to false;
    // every changed scrub output went from visible to `<secret>` (the summary is in
    // `kill_scrub.rs`).
    // The third (`contexts`) was re-blessed for FT-1568; 14 texts moved, all
    // long `password=` values followed by `;z` or `"x y` with no space in
    // front: the `;z` and the `"x` now go with the password.
    let want: [u64; 5] = [
        0xf3ea_9725_4d5d_9feb,
        0x3c3b_1e3e_89cf_7344,
        0xc377_e0a0_c6c0_788c,
        0x4e43_a9e9_acae_fcab,
        0xc7df_2d77_dca9_fd64,
    ];
    assert_eq!(got, want, "digests now: {got:#018x?}");
}
