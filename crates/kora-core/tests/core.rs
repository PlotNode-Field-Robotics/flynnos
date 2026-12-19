//! kora-core: scrubber, Drain, detectors, wire types, incidents, the update
//! policy, maintenance flows, durations and globs. All data is synthetic:
//! addresses come from the documentation ranges (192.0.2.0/24, 2001:db8::/32)
//! and planted secrets are assembled at run time from pieces, so no
//! secret-shaped string sits in the source.

use std::collections::BTreeSet;

use kora_core::detect::{
    self, Cusum, Direction, Finding, HourlyRate, Rarity, RarityVerdict, RateVerdict, Silence,
    TrendVerdict,
};
use kora_core::drain::{self, Change, Drain, DrainConfig};
use kora_core::dur::Dur;
use kora_core::glob;
use kora_core::incident::{DependencyMap, IncidentGrouper};
use kora_core::maintenance;
use kora_core::policy::{self, RebootMode, UpdateDecision, UpdateInputs, Window};
use kora_core::scrub::{ScrubConfig, Scrubber, looks_secret};
use kora_core::wire::{
    CheckOutcome, Event, Evidence, Heartbeat, Mode, Order, Precondition, Severity, Source, Step,
    Urgency, WOULD_HAVE_V, WouldHave, safe_arg,
};

// ---------------------------------------------------------------- secrets

fn fake_github() -> String {
    format!("{}{}_{}", "gh", "p", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8")
}
fn fake_aws() -> String {
    format!("{}{}{}", "AK", "IA", "Q7XW2M4K9T3R8P6N")
}
fn fake_jwt() -> String {
    [
        "ey",
        "JhbGciOiJIUzI1NiJ9",
        ".",
        "eyJzdWIiOiIxMjM0In0",
        ".",
        "abcDEF123ghiJKL456mno",
    ]
    .concat()
}
fn fake_key_block() -> String {
    let kind = ["OPENSSH", " PRIVATE"].concat();
    format!(
        "-----BEGIN {kind} KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQ\nAAAAAAAAAAEAAAAzAAAAC3NzaC1lZDI1NTE5\n-----END {kind} KEY-----"
    )
}
fn fake_slack() -> String {
    ["xo", "xb-", "123456789012-abcdefghijklMNOP"].concat()
}
fn fake_entropy() -> String {
    ["Zq8Xv2Lm9Np4", "Rt6Yw1Ks3Jd5", "Hf7Gb0Ca"].concat()
}

#[test]
fn scrub_github_aws_jwt_slack() {
    let mut s = Scrubber::new();
    for secret in [fake_github(), fake_aws(), fake_jwt(), fake_slack()] {
        let line = format!("deploy used {secret} today");
        let out = s.scrub(&line);
        assert!(
            !out.text.contains(&secret),
            "{secret} survived: {}",
            out.text
        );
        assert!(out.redactions.total() >= 1);
    }
}

#[test]
fn scrub_private_key_block_closed_and_cut_off() {
    let mut s = Scrubber::new();
    let block = fake_key_block();
    let out = s.scrub(&format!("key follows\n{block}\nafter"));
    assert!(out.text.contains("<private-key>"));
    assert!(
        !out.text
            .contains("b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQ")
    );
    assert!(out.text.ends_with("after"));
    // Cut off half way: everything from BEGIN on goes.
    let half = &block[..block.len() / 2];
    let out = s.scrub(half);
    assert_eq!(out.text, "<private-key>");
}

#[test]
fn scrub_auth_headers_and_key_values() {
    let mut s = Scrubber::new();
    let t = s.clean("GET /api Authorization: Bearer abcdefghijklmnop0123456789");
    assert!(t.contains("Bearer <secret>"), "{t}");
    let t = s.clean("Authorization: Basic dXNlcjpwYXNzd29yZA==");
    assert!(t.contains("Basic <secret>"), "{t}");
    let t = s.clean("login password=hunter2hunter2 user=x");
    assert!(
        t.contains("password=<secret>") && !t.contains("hunter2"),
        "{t}"
    );
    let t = s.clean(r#"{"api_key": "k-123-456", "other": 1}"#);
    assert!(t.contains("<secret>") && !t.contains("k-123-456"), "{t}");
    let t = s.clean("token validation failed for the request");
    assert_eq!(
        t, "token validation failed for the request",
        "ordinary words stay"
    );
    let t = s.clean("DB_PASSWORD: s3cr3t!");
    assert!(!t.contains("s3cr3t"), "{t}");
    let t = s.clean("client_secret=abc123def");
    assert!(!t.contains("abc123def"), "{t}");
}

#[test]
fn scrub_url_credentials_keep_scheme_and_host() {
    let mut s = Scrubber::new();
    let t = s.clean("fetch https://bob:pa55word@example.org/path failed");
    assert_eq!(t, "fetch https://<cred>@example.org/path failed");
}

#[test]
fn scrub_emails_and_home_paths() {
    let mut s = Scrubber::new();
    let t =
        s.clean("mail to someone@example.com from /home/alice/.config/app and /Users/bob/Library");
    assert!(t.contains("<email>"), "{t}");
    assert!(t.contains("/home/<user>/.config/app"), "{t}");
    assert!(t.contains("/Users/<user>/Library"), "{t}");
    assert!(!t.contains("alice") && !t.contains("bob"), "{t}");
    // Idempotent on an already scrubbed path.
    assert_eq!(s.clean("/home/<user>/x"), "/home/<user>/x");
}

#[test]
fn scrub_ipv4_stable_placeholders_per_run() {
    let mut s = Scrubber::new();
    let a = s.clean("Failed password for root from 192.0.2.10 port 22");
    let b = s.clean("Failed password for root from 192.0.2.11 port 22");
    let c = s.clean("again from 192.0.2.10");
    assert!(a.contains("<ip4:1>"), "{a}");
    assert!(b.contains("<ip4:2>"), "{b}");
    assert!(c.contains("<ip4:1>"), "{c}");
    assert!(!a.contains("192.0.2"));
    // A new run starts numbering again.
    let mut s2 = Scrubber::new();
    assert!(s2.clean("from 192.0.2.11").contains("<ip4:1>"));
    // Loopback and unspecified are kept; non-addresses are left alone.
    assert_eq!(
        s.clean("listen 127.0.0.1 and 0.0.0.0"),
        "listen 127.0.0.1 and 0.0.0.0"
    );
    assert_eq!(s.clean("version 999.1.2.3"), "version 999.1.2.3");
}

#[test]
fn scrub_ipv6_and_mac() {
    let mut s = Scrubber::new();
    let t = s.clean("peer 2001:db8::1 and 2001:db8:0:0::1 and fe80::1%eth0 via ::1");
    // 2001:db8::1 and 2001:db8:0:0::1 are the same address.
    assert!(t.starts_with("peer <ip6:1> and <ip6:1> and <ip6:2>"), "{t}");
    assert!(t.ends_with("::1"), "loopback kept: {t}");
    let t = s.clean("time 12:30:45 port aa:bb:cc:dd:ee:ff");
    assert_eq!(t, "time 12:30:45 port <mac>");
}

#[test]
fn scrub_high_entropy_but_not_hashes_or_uuids() {
    let mut s = Scrubber::new();
    let secret = fake_entropy();
    let t = s.clean(&format!("token {secret} end"));
    assert!(!t.contains(&secret), "{t}");
    let sha = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
    let uuid = "123e4567-e89b-12d3-a456-426614174000";
    let t = s.clean(&format!("image sha256:{sha} uuid {uuid}"));
    assert!(t.contains(sha) && t.contains(uuid), "{t}");
    assert!(!looks_secret("thisisaveryordinarylowercaseword"));
    assert!(looks_secret(&secret));
}

#[test]
fn scrub_strips_escapes_and_controls() {
    let mut s = Scrubber::new();
    let t = s.clean("\x1b[31mERROR\x1b[0m disk \x1b]0;title\x07gone\x07\x00bell");
    assert_eq!(t, "ERROR disk gone  bell");
    let t = s.clean("line one\nline\ttwo\r");
    assert_eq!(t, "line one\nline\ttwo ");
}

#[test]
fn scrub_invalid_utf8_is_lossy() {
    let mut s = Scrubber::new();
    let out = s.scrub_bytes(b"bad \xff\xfe bytes from 192.0.2.7");
    assert!(out.text.contains('\u{fffd}'));
    assert!(out.text.contains("<ip4:1>"));
}

#[test]
fn scrub_caps_huge_lines() {
    let mut s = Scrubber::with_config(ScrubConfig {
        max_bytes: 4096,
        ..ScrubConfig::default()
    });
    let big = "A".repeat(1024 * 1024);
    let out = s.scrub(&big);
    assert_eq!(out.truncated_bytes, 1024 * 1024 - 4096);
    assert!(out.text.len() < 4200);
    assert!(
        out.text
            .ends_with(&format!("[truncated {} bytes]", 1024 * 1024 - 4096))
    );
    // The default cap also holds for a 1 MB line of mixed junk.
    let mut s = Scrubber::new();
    let junk: String = (0..(1024 * 1024))
        .map(|i| if i % 7 == 0 { ':' } else { 'a' })
        .collect();
    let out = s.scrub(&junk);
    assert!(out.truncated_bytes > 0);
}

#[test]
fn scrub_cut_inside_a_multibyte_char() {
    let mut s = Scrubber::with_config(ScrubConfig {
        max_bytes: 5,
        ..ScrubConfig::default()
    });
    let out = s.scrub("abcd\u{00e9}fgh");
    assert!(out.text.starts_with("abcd\u{fffd}"), "{}", out.text);
}

#[test]
fn scrub_address_cap() {
    let mut s = Scrubber::with_config(ScrubConfig {
        max_bytes: 4096,
        max_addresses: 2,
    });
    s.clean("192.0.2.1 192.0.2.2");
    assert_eq!(s.clean("192.0.2.3"), "<ip4:many>");
    assert_eq!(s.clean("192.0.2.2"), "<ip4:2>");
}

// ------------------------------------------------- scrubber hardening (FT-810)

#[test]
fn scrub_ipv4_inside_ipv6_leaks_nothing() {
    let mut s = Scrubber::new();
    for (line, octets) in [
        ("peer ::ffff:192.0.2.1 connected", "192.0.2.1"),
        ("nat64 64:ff9b::192.0.2.33 reply", "192.0.2.33"),
        ("mapped [::ffff:198.51.100.7]:443", "198.51.100.7"),
    ] {
        let t = s.clean(line);
        assert!(t.contains("<ip6:"), "{line} -> {t}");
        for part in [".0.2.1", ".0.2.33", ".100.7", octets] {
            assert!(!t.contains(part), "{line} leaked {part}: {t}");
        }
    }
    // The same mapped address keeps one placeholder.
    let a = s.clean("from ::ffff:192.0.2.1");
    let b = s.clean("from ::FFFF:192.0.2.1");
    assert_eq!(a, b);
}

#[test]
fn scrub_leaves_code_paths_alone() {
    let mut s = Scrubber::new();
    for line in [
        "thread 'main' panicked at src/main.rs:10:5: std::fmt::Display not implemented",
        "error[E0277]: `T` doesn't implement `std::fmt::Display`",
        "called `Result::unwrap()` on an `Err` value: d::f",
        "at kora_core::scrub::Scrubber::scrub_inner (scrub.rs:120)",
        "C++: std::vector<int>::iterator a::b ::D Foo::Bar::baz()",
        "using namespace boost::asio; ::DeleteFileW failed",
        "dead::beef and cafe::f00d::x are not addresses",
    ] {
        assert_eq!(s.clean(line), line, "code line was changed");
    }
    // Real addresses next to code still go.
    let t = s.clean("std::net bound to 2001:db8::7 via fe80::1: ok");
    assert!(t.starts_with("std::net bound to <ip6:"), "{t}");
    assert!(!t.contains("2001:db8") && !t.contains("fe80"), "{t}");
    assert!(t.ends_with(": ok"), "{t}");
    let t = s.clean("addr:2001:db8::9 up");
    assert!(!t.contains("2001:db8"), "{t}");
}

#[test]
fn scrub_ipv4_with_leading_zeros() {
    let mut s = Scrubber::new();
    let a = s.clean("from 010.000.002.001 port 22");
    assert!(a.contains("<ip4:1>"), "{a}");
    assert!(!a.contains("010.000"), "{a}");
    let b = s.clean("from 192.000.002.010");
    let c = s.clean("from 192.0.2.10");
    assert_eq!(b, c, "zero-padded and plain forms are the same address");
    assert_eq!(s.clean("lo 127.000.000.001"), "lo 127.000.000.001");
}

#[test]
fn scrub_key_value_names_are_case_insensitive_and_by_part() {
    let mut s = Scrubber::new();
    let v = ["Xq7", "Vn2", "Pz9"].concat();
    for key in [
        "accessToken",
        "authToken",
        "refreshToken",
        "userpassword",
        "DBPASSWORD",
        "client_secret",
        "clientSecret",
        "private_key",
        "privateKey",
        "passwd",
        "pwd",
        "secret",
        "apikey",
        "APIKey",
        "X-Api-Key",
        "aws_secret_access_key",
        "spring.datasource.password",
        "Password",
    ] {
        for sep in ["=", ": ", " = "] {
            let line = format!("cfg {key}{sep}{v} done");
            let t = s.clean(&line);
            assert!(!t.contains(&v), "{line} -> {t}");
            assert!(t.contains(key), "key kept: {t}");
            assert!(t.ends_with(" done"), "{t}");
        }
    }
    // Names that only mention a secret word keep their value.
    for line in [
        "token_file=/etc/app/token.txt",
        "password_file: /run/secrets/db",
        "max_tokens=4096",
        "tokens_used: 512",
        "author=someone",
    ] {
        assert_eq!(s.clean(line), line);
    }
    // A pair hidden behind an ordinary one is still found.
    let t = s.clean(&format!("msg: password={v}"));
    assert_eq!(t, "msg: password=<secret>");
}

#[test]
fn scrub_key_value_shapes() {
    let mut s = Scrubber::new();
    let v = ["Xq7", "Vn2", "Pz9"].concat();
    // Space-separated flags.
    let t = s.clean(&format!("mysql --user app --password {v} --host db"));
    assert_eq!(t, "mysql --user app --password <secret> --host db");
    let t = s.clean(&format!("curl --token {v}"));
    assert_eq!(t, "curl --token <secret>");
    let t = s.clean(&format!("run -token \"{v} two\" -v"));
    assert_eq!(t, "run -token \"<secret>\" -v");
    // A flag followed by another flag is not a value.
    assert_eq!(
        s.clean("docker login --password-stdin --username x"),
        "docker login --password-stdin --username x"
    );
    // Quoted values with spaces go whole.
    let t = s.clean(&format!(
        r#"{{"password": "correct horse {v}", "user": "x"}}"#
    ));
    assert_eq!(t, r#"{"password": "<secret>", "user": "x"}"#);
    let t = s.clean(&format!("password='two words {v}' next"));
    assert_eq!(t, "password='<secret>' next");
    let t = s.clean(&format!(r#"secret="esc \" {v}" tail"#));
    assert_eq!(t, r#"secret="<secret>" tail"#);
    // A value starting with `<` is only skipped when it is our placeholder.
    assert_eq!(s.clean("password=<secret>"), "password=<secret>");
    let t = s.clean(&format!("password=<{v}>"));
    assert!(!t.contains(&v), "{t}");
    let t = s.clean(&format!("password=<script>{v}"));
    assert!(!t.contains(&v), "{t}");
    // Authorization header schemes.
    for scheme in ["Token", "Bearer", "Basic", "token"] {
        let t = s.clean(&format!("Authorization: {scheme} {v}"));
        assert_eq!(t, format!("Authorization: {scheme} <secret>"));
    }
    let t = s.clean(&format!("authorization={v}"));
    assert_eq!(t, "authorization=<secret>");
    let t = s.clean(&format!("Proxy-Authorization: Basic {v}"));
    assert_eq!(t, "Proxy-Authorization: Basic <secret>");
    // Scrubbing twice changes nothing more.
    let once = s.clean(&format!("token={v} Authorization: Bearer {v}"));
    assert_eq!(s.clean(&once), once);
}

#[test]
fn scrub_key_names_starting_with_underscore_or_digit_or_very_long() {
    let mut s = Scrubber::new();
    let v = ["hun", "ter", "2"].concat();
    for key in ["_password", "_auth", "__token", "2fa_token", "_authToken"] {
        let t = s.clean(&format!("{key}={v}"));
        assert_eq!(t, format!("{key}=<secret>"));
    }
    // .npmrc style.
    let t = s.clean(&format!("//registry.example.org/:_authToken={v}"));
    assert!(!t.contains(&v), "{t}");
    // Names longer than any fixed limit still lose their value.
    for len in [70usize, 100, 300] {
        let key = format!("{}_password", "a".repeat(len));
        let t = s.clean(&format!("{key}={v} end"));
        assert!(!t.contains(&v), "{len}: {t}");
        assert!(t.ends_with("=<secret> end"), "{len}: {t}");
    }
    let key = format!("{}_password", "a".repeat(91));
    assert_eq!(key.len(), 100);
    assert_eq!(s.clean(&format!("{key}={v}")), format!("{key}=<secret>"));
}

#[test]
fn scrub_long_secret_value_goes_whole() {
    let mut s = Scrubber::new();
    let v = "Ab1".repeat(400);
    let t = s.clean(&format!("password={v} tail"));
    assert_eq!(t, "password=<secret> tail");
    let t = s.clean(&format!("tool --token {v} tail"));
    assert_eq!(t, "tool --token <secret> tail");
}

#[test]
fn scrub_secret_name_at_the_value_cap() {
    let mut s = Scrubber::new();
    let secret = ["hun", "ter", "2"].concat();
    let name = ["pass", "word"].concat();
    // The reviewer's case: a 256-character value that ends inside the name.
    let line = format!("x={}{name}={secret}", "A".repeat(248));
    let t = s.clean(&line);
    assert!(!t.contains(&secret), "{t}");
    // The secret name crossing the cap at many offsets.
    for off in 240..=260 {
        let line = format!("x={}{name}={secret} end", "A".repeat(off));
        let t = s.clean(&line);
        assert!(!t.contains(&secret), "offset {off}: {t}");
        assert!(t.ends_with("=<secret> end"), "offset {off}: {t}");
    }
    // A long URL with the token right at the boundary.
    let tok = ["to", "ken"].concat();
    for pad in 220..=270 {
        let line = format!(
            "fetch url=https://example.org/{}?{tok}={secret}&page=2",
            "p".repeat(pad)
        );
        let t = s.clean(&line);
        assert!(!t.contains(&secret), "pad {pad}: {t}");
        assert!(t.contains("&page=2"), "pad {pad}: {t}");
    }
}

#[test]
fn scrub_repeated_pairs_stay_fast() {
    // `a=a=a=...` and `a:a:a:...` once made the key/value scan quadratic.
    let mut s = Scrubber::new();
    for unit in ["a=", "a:", "ab=c:", "x=y "] {
        let line = unit.repeat(16 * 1024 / unit.len());
        let start = std::time::Instant::now();
        let out = s.scrub(&line);
        let took = start.elapsed();
        assert_eq!(out.truncated_bytes, 0);
        // Generous: an unoptimised build on a slow CI runner. Quadratic
        // work took far longer.
        assert!(took.as_secs() < 5, "{unit:?} took {took:?}");
    }
}

#[test]
fn scrub_single_group_ipv6() {
    let mut s = Scrubber::new();
    for (line, gone) in [
        ("route 2001:: via eth0", "2001::"),
        ("prefix fd12:: assigned", "fd12::"),
        ("bound to ::2 now", "::2"),
    ] {
        let t = s.clean(line);
        assert!(!t.contains(gone), "{line} -> {t}");
        assert!(t.contains("<ip6:"), "{line} -> {t}");
    }
    assert_eq!(s.clean("call ::D and d::f"), "call ::D and d::f");
    assert_eq!(s.clean("loopback ::1"), "loopback ::1");
}

#[test]
fn scrub_prefixed_lower_case_tokens() {
    let mut s = Scrubber::new();
    let hex = ["0f3a9c7e21b4d58a6c13f0e9b2c47d18"; 2].concat();
    let tok = format!("{}_v1_{hex}", ["d", "op"].concat());
    let t = s.clean(&format!("using {tok} now"));
    assert_eq!(t, "using <secret> now");
    // Short dashed names stay.
    let name = "nginx-deployment-66b6c48dd5-4jq2n";
    assert_eq!(s.clean(name), name);
}

#[test]
fn scrub_private_key_line_by_line() {
    let mut s = Scrubber::new();
    let block = fake_key_block();
    let mut out = Vec::new();
    for line in format!("before\n{block}\nafter").lines() {
        out.push(s.clean(line));
    }
    assert_eq!(out.first().map(String::as_str), Some("before"));
    assert_eq!(out.last().map(String::as_str), Some("after"));
    for line in &out[1..out.len() - 1] {
        assert_eq!(line, "<private-key>", "{out:?}");
    }
    assert!(!s.in_private_key());
    // The END line with trailing text keeps the text.
    s.clean(block.lines().next().expect("begin"));
    assert!(s.in_private_key());
    let end = block.lines().last().expect("end");
    assert_eq!(s.clean(&format!("{end} done")), "<private-key> done");
    assert!(!s.in_private_key());
    // A block that never ends lets go after MAX_PEM_LINES lines.
    s.clean(block.lines().next().expect("begin"));
    for _ in 0..kora_core::scrub::MAX_PEM_LINES {
        assert_eq!(s.clean("body"), "<private-key>");
    }
    assert_eq!(s.clean("ordinary line"), "ordinary line");
}

/// Random tokens from an alphabet, with the xorshift generator.
fn random_tokens(alphabet: &[u8], lens: std::ops::Range<usize>, n: usize) -> Vec<String> {
    let mut x: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    (0..n)
        .map(|_| {
            let span = (lens.end - lens.start) as u64;
            let len = lens.start + (next() % span) as usize;
            (0..len)
                .map(|_| char::from(alphabet[(next() % alphabet.len() as u64) as usize]))
                .collect()
        })
        .collect()
}

#[test]
fn scrub_high_entropy_detects_random_tokens() {
    let b64url = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let hex = b"0123456789abcdef";
    let mut s = Scrubber::new();
    let mut rate = |toks: Vec<String>| {
        let missed: Vec<&String> = toks
            .iter()
            .filter(|t| s.clean(&format!("value {t} end")).contains(t.as_str()))
            .collect();
        eprintln!("missed {} of {}", missed.len(), toks.len());
        let caught = toks.len() - missed.len();
        caught as f64 / toks.len() as f64
    };
    let r = rate(random_tokens(b64url, 20..64, 2000));
    // Measured at 2 of 2000 missed (FT-823); was 0.97 before.
    assert!(r >= 0.995, "base64url 20-63: {r}");
    let r = rate(random_tokens(hex, 32..65, 500));
    assert!(r >= 0.99, "hex 32-64: {r}");
    let r = rate(random_tokens(hex, 20..32, 1000));
    assert!(r >= 0.90, "hex 20-31: {r}");
}

/// Realistic synthetic log lines with nothing secret in them.
const CLEAN_CORPUS: &[&str] = &[
    "Started Daily apt download activities.",
    "Started session-c12.scope - Session c12 of User admin.",
    "jellyfin.service: Main process exited, code=exited, status=1/FAILURE",
    "jellyfin.service: Failed with result 'exit-code'.",
    "systemd-journald[312]: Journal started",
    "systemd-tmpfiles-setup.service: Deactivated successfully.",
    "NetworkManager[801]: <info>  [1734300000.1234] device (enp3s0): state change: activated -> deactivated",
    "kernel: EXT4-fs (sdb1): mounted filesystem 7c1a0d2e-4b8f-4e2a-9c3d-5f6a7b8c9d0e r/w with ordered data mode",
    "kernel: usb 2-1: new SuperSpeed USB device number 4 using xhci_hcd",
    "kernel: sd 6:0:0:0: [sdb] 5860533168 512-byte logical blocks: (3.00 TB/2.73 TiB)",
    "kernel: x86/fpu: Supporting XSAVE feature 0x001: 'x87 floating point registers'",
    "kernel: ACPI: \\_SB_.PCI0.GP17.XHC0: PM: Power Resources [PWRX]",
    "kernel: nvme nvme0: 16/0/0 default/read/poll queues",
    "kernel: Out of memory: Killed process 4242 (python3) total-vm:812345kB, anon-rss:512000kB",
    "kernel: CPU0: Core temperature above threshold, cpu clock throttled (total events = 1)",
    "kernel: BTRFS info (device dm-0): first mount of filesystem 1f2e3d4c-5b6a-7980-a1b2-c3d4e5f6a7b8",
    "kernel: Linux version 6.8.0-49-generic (buildd@lcy02-amd64-103) (x86_64-linux-gnu-gcc-13)",
    "kernel: Command line: BOOT_IMAGE=/vmlinuz-6.8.0-49-generic root=UUID=0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8f9 ro quiet splash",
    "kernel: microcode: Current revision: 0x0a201210",
    "sshd[2211]: Accepted publickey for admin from <ip4:1> port 50122 ssh2: ED25519 SHA256:Zx9yW8vU7tS6rQ5pO4nM3lK2jI1hG0fEdCbAq7Rw3Tk",
    "sshd[2212]: Connection closed by authenticating user root <ip4:2> port 41022 [preauth]",
    "sshd[2213]: Disconnected from invalid user oracle <ip4:3> port 52144 [preauth]",
    "sudo: admin : TTY=pts/0 ; PWD=/srv ; USER=root ; COMMAND=/usr/bin/apt upgrade",
    "CRON[3300]: (root) CMD (cd / && run-parts --report /etc/cron.hourly)",
    "smartd[700]: Device: /dev/sdb [SAT], SMART Usage Attribute: 194 Temperature_Celsius changed from 64 to 62",
    "smartd[700]: Device: /dev/sda [SAT], 8 Currently unreadable (pending) sectors",
    "dockerd[1022]: time=\"2026-12-15T18:46:19.081234567Z\" level=info msg=\"ignoring event\" container=3f4e5d6c7b8a module=libcontainerd namespace=moby topic=/tasks/delete type=\"*events.TaskDelete\"",
    "dockerd[1022]: level=warning msg=\"cleaning up after shim disconnected\" namespace=moby",
    "containerd[900]: time=\"2026-12-15T18:46:20Z\" level=info msg=\"loading plugin \\\"io.containerd.event.v1.publisher\\\"...\" type=io.containerd.event.v1",
    "docker: pulling image ghcr.io/linuxserver/sonarr:latest@sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
    "docker: container radarr (image lscr.io/linuxserver/radarr:5.2.6) health_status: unhealthy",
    "kubelet: Pod kube-system/coredns-5d78c9869d-x2k9p status Running",
    "kubelet: \"Killing container with a grace period\" pod=\"default/nginx-deployment-66b6c48dd5-4jq2n\" containerName=\"nginx\"",
    "nginx: 203.0.113.9 - - [15/Dec/2026:18:46:19 -0700] \"GET /api/v1/items?limit=50&offset=100 HTTP/1.1\" 200 5123 \"-\" \"Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36\"",
    "nginx: upstream timed out (110: Connection timed out) while reading response header from upstream",
    "Jellyfin.Server.Implementations.Users.UserManager: Authentication request for admin has succeeded.",
    "MediaBrowser.Controller.MediaEncoding.TranscodeManager: FFmpeg exited with code 0",
    "Emby.Server.Implementations.ScheduledTasks.TaskManager: RefreshMediaLibraryTask Completed after 2 minute(s)",
    "[ERR] Jellyfin.Api.Middleware.ExceptionMiddleware: Error processing request. URL GET /Items/0123abcd/PlaybackInfo.",
    "System.IO.IOException: Input/output error : '/mnt/media/Movies/Example (2020)/Example.mkv'",
    "   at System.IO.RandomAccess.ReadAtOffset(SafeFileHandle handle, Span`1 buffer, Int64 fileOffset)",
    "   at Microsoft.AspNetCore.Server.Kestrel.Core.Internal.Http.HttpProtocol.ProcessRequests[TContext](IHttpApplication`1 application)",
    "Traceback (most recent call last):",
    "  File \"/usr/lib/python3/dist-packages/apt/progress/base.py\", line 154, in update",
    "ModuleNotFoundError: No module named 'homeassistant.components.mobile_app'",
    "java.lang.NullPointerException: Cannot invoke \"String.length()\" because \"<local1>\" is null",
    "\tat org.springframework.web.servlet.FrameworkServlet.processRequest(FrameworkServlet.java:1014)",
    "thread 'tokio-runtime-worker' panicked at crates/flynnosd/src/portal.rs:427:13:",
    "error[E0599]: no method named `saturating_sub` found for type `f64` in the current scope",
    "warning: unused import: `std::collections::BTreeMap`",
    "apt: The following packages will be upgraded: libssl3t64 linux-image-6.8.0-50-generic openssh-server",
    "apt: Get:1 http://archive.ubuntu.com/ubuntu noble-updates/main amd64 libc6 amd64 2.39-0ubuntu8.3 [3,262 kB]",
    "unattended-upgrades: Packages that will be upgraded: libgnutls30t64 python3-urllib3",
    "dpkg: error processing package linux-image-6.8.0-50-generic (--configure):",
    "snapd[1200]: storehelpers.go:769: cannot refresh snap \"core22\": snap has no updates available",
    "systemd-resolved[600]: Using degraded feature set UDP instead of UDP+EDNS0 for DNS server <ip4:4>.",
    "chronyd[500]: Selected source <ip4:5> (2.debian.pool.ntp.org)",
    "avahi-daemon[650]: Registering new address record for <ip6:1> on enp3s0.*.",
    "wpa_supplicant[810]: wlp2s0: CTRL-EVENT-CONNECTED - Connection to <mac> completed [id=0 id_str=]",
    "homeassistant: Setup of domain mobile_app took 0.4 seconds",
    "homeassistant: Error fetching sensor.solar_production_today data: TimeoutError",
    "homeassistant: Updating zha switch took longer than the scheduled update interval 0:00:30",
    "qbittorrent: Torrent \"Example.Linux.ISO.x86_64.2026\" finished downloading",
    "gluetun: INFO [vpn] connected to server example-region-01 with protocol wireguard",
    "prowlarr: [Info] IndexerFactory: Indexer ExampleIndexer health check succeeded",
    "sonarr: [Warn] DownloadedEpisodesImportService: No files found are eligible for import in /downloads/complete",
    "postgres[2000]: LOG:  checkpoint complete: wrote 1234 buffers (7.5%); 0 WAL file(s) added, 0 removed, 1 recycled",
    "postgres[2000]: ERROR:  duplicate key value violates unique constraint \"items_pkey\"",
    "redis: 1:M 15 Dec 2026 18:46:19.081 * Background saving terminated with success",
    "git: HEAD is now at bf395ff Docs reach tickets: upload by path on ARCADE",
    "git: Updating 89408bc1..bf395fff Fast-forward",
    "cargo: Compiling kora-core v0.1.0 (/srv/build/flynnos/crates/kora-core)",
    "cargo: Finished `release` profile [optimized] target(s) in 1m 42s",
    "rustc: note: required by a bound in `serde::de::Deserialize::deserialize`",
    "grafana: logger=context userId=1 orgId=1 uname=admin t=2026-12-15T18:46:19.08-07:00 level=info msg=\"Request Completed\" method=GET path=/api/live/ws status=-1",
    "prometheus: ts=2026-12-15T18:46:19.081Z caller=head.go:1293 level=info component=tsdb msg=\"WAL checkpoint complete\" first=1023 last=1024 duration=21.334ms",
    "certbot: Certificate not yet due for renewal; no action taken.",
    "UFW BLOCK IN=enp3s0 OUT= MAC=<mac>:08:00 SRC=<ip4:6> DST=<ip4:7> LEN=60 TOS=0x00 PREC=0x00 TTL=52 ID=54321 DF PROTO=TCP SPT=443 DPT=51234",
    "audit: type=1400 audit(1734300000.123:456): apparmor=\"DENIED\" operation=\"open\" profile=\"snap.firefox.firefox\" name=\"/proc/1234/oom_score_adj\"",
    "polkitd[900]: Registered Authentication Agent for unix-session:c12 (system bus name :1.234, object path /org/freedesktop/PolicyKit1/AuthenticationAgent, locale en_US.UTF-8)",
    "dbus-daemon[400]: [system] Activating via systemd: service name='org.freedesktop.hostname1' unit='dbus-org.freedesktop.hostname1.service'",
    "gnome-shell[1500]: JS ERROR: TypeError: this._settings is null _init@resource:///org/gnome/shell/ui/panel.js:123:9",
    "fwupd[1800]: Daemon ready for requests (locale en_US.UTF-8)",
    "thermald[700]: sysfs write failed /sys/devices/virtual/thermal/cooling_device3/cur_state",
    "rsync: sent 1,234,567 bytes  received 2,345 bytes  246,982.40 bytes/sec",
    "borg: Archive name: nuc-2026-12-15T18:46:19 Archive fingerprint: (labelled elsewhere)",
    "restic: snapshot 4f5e6d7c saved",
    "mount: /mnt/media: can't read superblock on /dev/sdb1.",
    "zfs: pool 'tank' state: ONLINE scan: scrub repaired 0B in 01:23:45 with 0 errors",
    "mdadm: DegradedArray event detected on md device /dev/md0",
    "EDAC MC0: 1 CE memory read error on CPU_SrcID#0_Ha#0_Chan#1_DIMM#0",
    "mce: [Hardware Error]: Machine check events logged",
    "rpi: Undervoltage detected! (0x00050005)",
    "VideoCore: hdmi_status_show: HDMI0 connected, 1920x1080@60",
    "pipewire[1400]: spa.alsa: front:0p: (0 suppressed) snd_pcm_avail after recover: Broken pipe",
    "flynnosd[3000]: served get ids=[FT-810] in 12ms",
    "flynnosd[3000]: session s-1155-dw5n brief marker m:19143",
    "kora: incident inc-7f3e2a opened for DV-13 cause mount_missing:/mnt/media",
    "tentacle: heartbeat sent seq=1234 spool=0 drops=0",
    "AppArmor parser error for /etc/apparmor.d/usr.sbin.cupsd in profile /etc/apparmor.d/usr.sbin.cupsd at line 42",
    "ImportError: cannot import name 'ExampleSensorEntityDescription' from 'homeassistant.components.sensor'",
    "WARNING: CPU random generator seem to be failing, disabling hardware random number generation",
    "ACPI BIOS Error (bug): Could not resolve symbol [\\_SB.PCI0.LPCB.HEC.ECAV], AE_NOT_FOUND",
    "i915 0000:00:02.0: [drm] GuC firmware i915/kbl_guc_70.1.1.bin version 70.1",
    "iwlwifi 0000:02:00.0: loaded firmware version 77.f92b5fed.0 cc-a0-77.ucode op_mode iwlmvm",
    "nouveau 0000:01:00.0: DRM: VRAM: 2048 MiB",
    "systemd[1]: Reached target multi-user.target - Multi-User System.",
    "systemd[1]: Startup finished in 3.521s (kernel) + 12.044s (userspace) = 15.566s.",
    "systemd[1]: Condition check resulted in Load AppArmor profiles managed internally by snapd being skipped.",
    "ExampleServiceConfigurationLoader2026 loaded 12 entries",
    "LibraryMonitorRefreshTask2 completed with ItemsUpdated=42",
    "net.ipv4.conf.all.rp_filter = 1",
    "vm.dirty_background_ratio=5 vm.swappiness=10",
    "CONFIG_DEBUG_INFO_BTF_MODULES=y CONFIG_X86_X2APIC=y",
];

#[test]
fn scrub_high_entropy_false_positives_stay_rare() {
    let mut s = Scrubber::new();
    let mut hit = Vec::new();
    for line in CLEAN_CORPUS {
        let out = s.scrub(line);
        if out.redactions.counts.contains_key("high_entropy") {
            hit.push((line, out.text));
        }
    }
    let rate = hit.len() as f64 / CLEAN_CORPUS.len() as f64;
    // Measured at 0 of 114 lines; allow a little slack for future rules.
    assert!(rate <= 0.02, "false positive rate {rate}: {hit:#?}");
    // UUIDs, labelled digests and paths survive.
    let find = |needle: &str| {
        CLEAN_CORPUS
            .iter()
            .find(|l| l.contains(needle))
            .copied()
            .expect("corpus line")
    };
    let t = s.clean(find("mounted filesystem 7c1a"));
    assert!(t.contains("7c1a0d2e-4b8f-4e2a-9c3d-5f6a7b8c9d0e"), "{t}");
    let t = s.clean(find("@sha256:"));
    assert!(t.contains("sha256:9f86d081"), "{t}");
    eprintln!("corpus: {} of {} lines hit", hit.len(), CLEAN_CORPUS.len());
}

#[test]
fn scrub_high_entropy_lower_hex() {
    let mut s = Scrubber::new();
    let hex32 = ["0f3a9c", "7e21b4", "d58a6c", "13f0e9", "b2c47d", "18"].concat();
    let t = s.clean(&format!("api key {hex32} set"));
    assert_eq!(t, "api key <secret> set");
    let hex64 = hex32.repeat(2);
    let t = s.clean(&format!("session {hex64}"));
    assert_eq!(t, "session <secret>");
    // A secret inside a path loses only the segment.
    let t = s.clean(&format!("/var/lib/app/{hex32}/state"));
    assert_eq!(t, "/var/lib/app/<secret>/state");
}

// ------------------------------------- scrubber leaks found by Forge (FT-823)

/// Does any run of `min` characters of `secret` survive in `out`?
fn leaks(out: &str, secret: &str, min: usize) -> bool {
    let b = secret.as_bytes();
    b.len() >= min && (0..=b.len() - min).any(|i| out.contains(&secret[i..i + min]))
}

/// Standard base64 with padding (a test helper; kora-core has no encoder).
fn b64(raw: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in raw.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(A[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[test]
fn scrub_base64_right_after_the_scheme() {
    let mut s = Scrubber::new();
    // Base64 with a `/` in it, straight after `scheme://`: the short piece
    // after the slash used to survive as a "path".
    let tok = ["Zq8Xv2Lm9Np4Rt6Yw1Ks", "/", "3Jd5Hf7Gb0CaUe2"].concat();
    for line in [
        format!("redis://{tok}"),
        format!("connect redis://{tok} failed"),
        format!("url=amqp://{tok}/vhost"),
        format!("redis:///{tok}"),
        format!("redis://{tok}=="),
    ] {
        let out = s.scrub(&line);
        assert!(!leaks(&out.text, &tok, 6), "{line} -> {}", out.text);
        assert!(out.redactions.total() > 0, "{line}");
    }
    let t = s.clean(&format!("connect redis://{tok} failed"));
    assert!(t.starts_with("connect redis://<secret>"), "{t}");
    assert!(t.ends_with(" failed"), "{t}");
    // A short first piece before the slash.
    let tok2 = ["Ab", "/", "Zq8Xv2Lm9Np4Rt6Yw1Ks3Jd5Hf7Gb"].concat();
    let t = s.clean(&format!("redis://{tok2}"));
    assert!(!leaks(&t, &tok2, 6), "{t}");
    // A `+` never appears in a host name.
    let tok3 = ["Zq8Xv2Lm", "+", "Np4Rt6"].concat();
    let t = s.clean(&format!("redis://{tok3}"));
    assert_eq!(t, "redis://<secret>");
    // A token as the user part, and an empty user with a password.
    let user = ["Zq8Xv2Lm9Np4", "Rt6Yw1Ks"].concat();
    let t = s.clean(&format!(
        "git clone https://{user}@git.example.org/team/repo.git"
    ));
    assert_eq!(
        t,
        "git clone https://<secret>@git.example.org/team/repo.git"
    );
    let pw = ["hun", "ter", "2x"].concat();
    let t = s.clean(&format!("redis://:{pw}@cache.example.org:6379/0"));
    assert_eq!(t, "redis://<cred>@cache.example.org:6379/0");
    // URLs without credentials stay as they are.
    for url in [
        "https://example.org/api/v1/items?limit=50&offset=100",
        "redis://cache.example.org:6379/0",
        "redis://localhost/0",
        "postgres://db.example.org:5432/appdb",
        "file:///var/lib/app/state.db",
        "http://nas-01:8096/Items/PlaybackInfo",
        "redis://DESKTOP-4F7G2HJ:6379",
        "https://example.org/Library/Caches/ExampleApp/index.html",
        "mqtt://homeassistant/devices/livingroom_sensor",
    ] {
        assert_eq!(s.clean(url), url);
    }
}

#[test]
fn scrub_random_base64_with_word_runs() {
    let mut s = Scrubber::new();
    // 44 characters of base64 where two word-like runs (`plover`,
    // `lanterns`) cover about 0.32 of it: it used to pass as an identifier.
    let tok = [
        "Q7xZ",
        "plover",
        "4Kq9Vt2Jw8R",
        "lanterns",
        "3Hm6Xc1Bz5Nf0Dy",
    ]
    .concat();
    assert_eq!(tok.len(), 44);
    assert!(looks_secret(&tok), "{tok}");
    let t = s.clean(&format!("value {tok} end"));
    assert_eq!(t, "value <secret> end");
    // Bearer-style base64url with a word in it, and bare (issue 10 shape).
    let bearer = ["kT9", "garden", "Qw3_Zp7Xr2", "harbor", "Lm5Yv8Nc4Bj1"].concat();
    assert_eq!(s.clean(&bearer), "<secret>");
    // Identifiers stay.
    for id in [
        "ExampleServiceConfigurationLoader2026",
        "LibraryMonitorRefreshTask2",
        "HttpProtocol2ProcessRequests",
        "getHTTPResponseCode2",
        "XMLHttpRequestEventTarget2",
        "NSURLSessionDataTask2Delegate",
        "AbstractSingletonProxyFactoryBean",
        "org_freedesktop_hostname1",
        "CONFIG_DEBUG_INFO_BTF_MODULES",
        "TemperatureSensorV2Controller",
        "MyApp_v2_3_1_release",
        "aarch64-unknown-linux-musl",
        "HomeAssistantCoreV2026",
        "getUserByIdAsync2",
        "WiFiManagerClientImpl2",
        "kIOPMAssertionTypeNoIdleSleep2",
        "TxQueue0BytesSent123",
        "QEMU_GUEST_AGENT_V7_2",
        "BackupJob_2026_12_15_Nightly",
        "eth0RxDropped4567Bytes",
        "VideoCoreHdmi0Status1080p",
    ] {
        assert!(!looks_secret(id), "{id}");
        assert_eq!(
            s.clean(&format!("loaded {id} ok")),
            format!("loaded {id} ok")
        );
    }
}

#[test]
fn scrub_standard_base64_with_slashes_and_padding() {
    let b64std = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = Scrubber::new();
    let toks = random_tokens(b64std, 32..57, 2000);
    let mut missed = 0;
    for (i, t) in toks.iter().enumerate() {
        let tok = format!("{t}{}", "=".repeat(i % 3));
        let out = s.clean(&format!("value {tok} end"));
        if leaks(&out, t, 8) {
            missed += 1;
        }
    }
    eprintln!("standard base64: missed {missed} of {}", toks.len());
    assert!(missed <= 10, "standard base64 32-56: missed {missed}");
    // Issue 9 shape: starts with `/`, ends in padding.
    let tok = ["/Zq8Xv2Lm9Np4Rt6Yw1Ks3Jd", "/", "5Hf7Gb0CaUe2Wq", "="].concat();
    let t = s.clean(&tok);
    assert!(!leaks(&t, &tok, 6), "{t}");
    // Paths keep their plain parts; a secret takes only its segment.
    let hex32 = ["0f3a9c", "7e21b4", "d58a6c", "13f0e9", "b2c47d", "18"].concat();
    let t = s.clean(&format!("/var/lib/app/{hex32}/state"));
    assert_eq!(t, "/var/lib/app/<secret>/state");
    let rnd = fake_entropy();
    let t = s.clean(&format!("/srv/cache/{rnd}/MacOS/v2"));
    assert!(!t.contains(&rnd) && !t.contains("MacOS"), "{t}");
    assert!(t.starts_with("/srv/cache/") && t.ends_with("/v2"), "{t}");
    for path in [
        "/usr/lib/x86_64-linux-gnu/libc",
        "/Library/Caches/ExampleApp/ABCDEF12",
        "/var/lib/docker/overlay2/l/ABCDEFGH12345678",
        "/mnt/media/Movies/Example (2020)/Example.mkv",
    ] {
        assert_eq!(s.clean(path), path);
    }
}

#[test]
fn scrub_base64_of_known_token_shapes() {
    let mut s = Scrubber::new();
    // Issue 8 shape: base64 of an AWS key id, bare. Too little entropy for
    // rule 11 on its own.
    for secret in [fake_aws(), fake_github(), fake_slack()] {
        let tok = b64(secret.as_bytes());
        let t = s.clean(&tok);
        assert_eq!(t, "<secret>", "{secret}");
        let t = s.clean(&format!("cfg blob {tok} loaded"));
        assert_eq!(t, "cfg blob <secret> loaded");
    }
}

#[test]
fn scrub_tokens_glued_to_short_options() {
    let mut s = Scrubber::new();
    let aws = fake_aws();
    // AWS key ids, and the other prefixed shapes, glued to `-p` or after
    // `=` / `:` / `_`.
    assert_eq!(
        s.clean(&format!("mysql -p{aws} -h db")),
        "mysql -p<aws-key> -h db"
    );
    assert_eq!(s.clean(&format!("run -k{aws}")), "run -k<aws-key>");
    assert_eq!(s.clean(&format!("key={aws}")), "key=<aws-key>");
    assert_eq!(s.clean(&format!("key:{aws}")), "key:<aws-key>");
    assert_eq!(s.clean(&format!("AWS_KEY_{aws}")), "AWS_KEY_<aws-key>");
    let asia = ["AS", "IA", "Q7XW2M4K9T3R8P6N"].concat();
    assert_eq!(s.clean(&format!("tool -p{asia}")), "tool -p<aws-key>");
    let t = s.clean(&format!("git -p{}", fake_github()));
    assert_eq!(t, "git -p<github-token>");
    let t = s.clean(&format!("bot -t{}", fake_slack()));
    assert_eq!(t, "bot -t<slack-token>");
    let sk = ["s", "k-", "proj-Zq8Xv2Lm9Np4Rt6Yw1Ks3Jd5"].concat();
    let t = s.clean(&format!("client -k{sk}"));
    assert_eq!(t, "client -k<api-key>");
    // The value of `-p<value>` after a password-taking command, and of
    // `--password=<value>`.
    let pw = ["hun", "ter", "2x"].concat();
    for (line, want) in [
        (
            format!("mysql -uroot -p{pw} appdb"),
            "mysql -uroot -p<secret> appdb",
        ),
        (
            format!("mysqldump -p'{pw} two' appdb"),
            "mysqldump -p'<secret>' appdb",
        ),
        (
            format!("/usr/bin/mariadb -h db -p{pw}"),
            "/usr/bin/mariadb -h db -p<secret>",
        ),
        (
            format!("sshpass -p{pw} ssh host"),
            "sshpass -p<secret> ssh host",
        ),
        (
            format!("mysql --password={pw} appdb"),
            "mysql --password=<secret> appdb",
        ),
        (format!("tool -pXq7{pw}Vn2"), "tool -p<secret>"),
    ] {
        assert_eq!(s.clean(&line), want);
    }
    // `-p` that is not a password stays.
    for line in [
        "cc -pthread -O2 -o app main.c",
        "gcc -pedantic -pipe main.c",
        "ssh -p2222 host",
        "docker run -p8080:80 nginx",
        "cargo build -pkora-core",
        "mkdir -p /srv/app",
        "tar -pxf backup.tar",
    ] {
        assert_eq!(s.clean(line), line);
    }
}

#[test]
fn scrub_common_values_unchanged() {
    let mut s = Scrubber::new();
    for line in [
        "uuid 123e4567-e89b-12d3-a456-426614174000",
        "mounted filesystem 7c1a0d2e-4b8f-4e2a-9c3d-5f6a7b8c9d0e",
        "pulled sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
        "git: HEAD is now at bf395ff Docs reach tickets",
        "git: Updating 89408bc1..bf395fff Fast-forward",
        "GET https://example.org/api/v1/items?limit=50 200",
    ] {
        assert_eq!(s.clean(line), line);
    }
}

// --------------------------- scrubber leaks found by Forge, round 2 (FT-824)

/// An `sk-` style key of 32 characters, assembled from pieces.
fn fake_sk() -> String {
    ["s", "k-", "Zq8Xv2Lm9Np4", "Rt6Yw1Ks3Jd5", "Hf7Gb"].concat()
}

/// Lower-case hex of bytes (a test helper).
fn hex(raw: &[u8]) -> String {
    raw.iter().map(|b| format!("{b:02x}")).collect()
}

/// Percent-encoding of everything but letters, digits and `-_.~`.
fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// A few ASCII letters swapped for Cyrillic look-alikes.
fn look_alike(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'a' => '\u{0430}',
            'e' => '\u{0435}',
            'o' => '\u{043E}',
            's' => '\u{0455}',
            'A' => '\u{0410}',
            'K' => '\u{041A}',
            _ => c,
        })
        .collect()
}

const HEX32: &str = "0f3a9c7e21b4d58a6c13f0e9b2c47d18";

#[test]
fn scrub_labelled_digest_needs_the_right_size() {
    let mut s = Scrubber::new();
    // Issue 29 shape: `sha256:` in front of 48 hex characters is no digest.
    let hex48 = format!("{HEX32}{}", &HEX32[..16]);
    assert_eq!(s.clean(&format!("\"sha256:{hex48}")), "\"sha256:<secret>");
    // Issue 30 shape: hex of a private key block behind the label.
    let key = hex(fake_key_block().as_bytes());
    assert_eq!(s.clean(&format!("\"sha256:{key}")), "\"sha256:<secret>");
    // The right size, but hex of text: not a digest either.
    let sk = fake_sk();
    assert_eq!(sk.len(), 32);
    let t = s.clean(&format!("pulled sha256:{}", hex(sk.as_bytes())));
    assert_eq!(t, "pulled sha256:<secret>");
    // Real-shaped digests stay: hex of the right size, and an SSH
    // fingerprint (base64 of 32 bytes, 43 characters).
    let hex40 = format!("{HEX32}{}", &HEX32[..8]);
    for line in [
        "pulled sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
            .to_string(),
        "ED25519 SHA256:Zx9yW8vU7tS6rQ5pO4nM3lK2jI1hG0fEdCbAq7Rw3Tk".to_string(),
        format!("file md5:{HEX32} ok"),
        format!("object sha1={hex40}"),
    ] {
        assert_eq!(s.clean(&line), line);
    }
}

#[test]
fn scrub_base64_and_hex_of_any_secret() {
    let mut s = Scrubber::new();
    let pw = ["hun", "ter", "2xyzQ"].concat();
    let secrets = [
        fake_sk(),
        fake_aws(),
        fake_github(),
        fake_slack(),
        fake_jwt(),
        fake_key_block(),
        format!("password={pw}"),
        format!("{{\"apiKey\": \"{pw}\"}}"),
        format!("postgres://app:{pw}@db.example.org:5432/x"),
        format!("Authorization: Bearer {}", fake_entropy()),
    ];
    for secret in &secrets {
        let once = b64(secret.as_bytes());
        for enc in [once.clone(), hex(secret.as_bytes()), b64(once.as_bytes())] {
            for line in [
                enc.clone(),
                format!("cfg blob {enc} loaded"),
                format!("\"sha256:{enc}"),
                format!("{{\"blob\":\"{enc}\"}}"),
            ] {
                let out = s.scrub(&line);
                assert!(!leaks(&out.text, &enc, 8), "{line} -> {}", out.text);
                assert!(out.redactions.any_secret(), "{line}");
            }
        }
    }
    // Issue 31 shape: base64 of an `sk-` key, bare.
    assert_eq!(s.clean(&b64(fake_sk().as_bytes())), "<secret>");
}

#[test]
fn scrub_percent_encoded_and_look_alike_secrets() {
    let mut s = Scrubber::new();
    let pw = ["hun", "ter", "2xyzQ"].concat();
    let url = format!("postgres://app:{pw}@db.example.org:5432/x");
    for line in [
        format!("dsn={}", pct(&url)),
        pct(&url),
        format!("GET /cb?next={} 302", pct(&url)),
        format!("dsn={}", pct(&pct(&url))),
        format!("q={}", pct(&format!("password={pw}!"))),
    ] {
        let out = s.scrub(&line);
        assert!(!out.text.contains(&pw), "{line} -> {}", out.text);
        assert!(out.redactions.any_secret(), "{line}");
    }
    let t = s.clean(&format!("dsn={}", pct(&url)));
    assert_eq!(t, "dsn=postgres://<cred>@db.example.org:5432/x");
    // Base64 with `+`, `/` and padding, percent-encoded: each piece is too
    // short for rule 11 until the run is decoded.
    let parts = ["Zq8Xv2Lm9N", "p4Rt6Yw1Ks", "3Jd5Hf7Gb0", "CaUe2Wq7Rt"];
    let tok = format!("{}+{}/{}+{}==", parts[0], parts[1], parts[2], parts[3]);
    let t = s.clean(&format!("blob {} end", pct(&tok)));
    assert!(parts.iter().all(|p| !t.contains(p)), "{t}");
    // Look-alike letters, full-width letters, zero-width characters and
    // JSON `\u` escapes.
    assert_eq!(
        s.clean(&format!("key {} used", look_alike(&fake_sk()))),
        "key <api-key> used"
    );
    assert_eq!(
        s.clean(&format!("id {}", look_alike(&fake_aws()))),
        "id <aws-key>"
    );
    let wide: String = fake_github()
        .chars()
        .map(|c| char::from_u32(u32::from(c) + 0xFEE0).unwrap_or(c))
        .collect();
    assert_eq!(s.clean(&format!("t={wide}")), "t=<github-token>");
    let zw: String = fake_github()
        .chars()
        .enumerate()
        .flat_map(|(i, c)| {
            if i % 4 == 3 {
                vec![c, '\u{200B}']
            } else {
                vec![c]
            }
        })
        .collect();
    assert_eq!(
        s.clean(&format!("token {zw} ok")),
        "token <github-token> ok"
    );
    let esc = fake_sk().replacen('k', "\\u006b", 1);
    assert_eq!(
        s.clean(&format!("{{\"key\":\"{esc}\"}}")),
        "{\"key\":\"<api-key>\"}"
    );
    // Encoded or non-ASCII text with nothing secret in it stays as it is.
    for line in [
        "GET /search?q=hello%20world&page=2 200",
        "progress 50% done",
        "\u{041E}\u{0448}\u{0438}\u{0431}\u{043A}\u{0430}: no route",
        "caf\u{00E9} opened",
        "{\"msg\":\"caf\\u00e9\"}",
        "path /srv/media/%E2%9C%93/file",
    ] {
        assert_eq!(s.clean(line), line);
    }
}

#[test]
fn scrub_escaped_json_secrets() {
    let mut s = Scrubber::new();
    let pw = ["hun", "ter", "2xyzQ"].concat();
    let e1 = r#"\""#;
    let e2 = r#"\\\""#;
    for e in [e1, e2] {
        let line = format!("{{{e}password{e}:{e}{pw}{e}}}");
        assert_eq!(s.clean(&line), format!("{{{e}password{e}:{e}<secret>{e}}}"));
        let line = format!("{{{e}apiKey{e}: {e}{pw}{e}, {e}user{e}: {e}x{e}}}");
        let t = s.clean(&line);
        assert!(!t.contains(&pw), "{t}");
        assert!(t.contains(&format!("{e}user{e}: {e}x{e}")), "{t}");
    }
    let t = s.clean(&format!(r#"msg="{{\"token\":\"{pw}\"}}" level=info"#));
    assert_eq!(t, r#"msg="{\"token\":\"<secret>\"}" level=info"#);
    let benign = r#"{\"level\":\"info\",\"msg\":\"ok\"}"#;
    assert_eq!(s.clean(benign), benign);
}

#[test]
fn scrub_secret_after_password_in_prose() {
    let mut s = Scrubber::new();
    let tok = fake_entropy();
    let t = s.clean(&format!(
        "ERROR: failed to authenticate user svc-backup with password {tok} for host 192.0.2.45"
    ));
    assert_eq!(
        t,
        "ERROR: failed to authenticate user svc-backup with password <secret> for host <ip4:1>"
    );
    // Issue 28 shape: the same line after about 6 KiB of other fields.
    let mut pad = String::new();
    let mut i = 0;
    while pad.len() < 6 * 1024 {
        pad.push_str(&format!("f{i}=ok{} ", i % 1000));
        i += 1;
    }
    let out = s.scrub(&format!("{pad}ERROR: login with password {tok} for host"));
    assert_eq!(out.truncated_bytes, 0);
    assert!(
        !leaks(&out.text, &tok, 8),
        "{}",
        &out.text[out.text.len() - 80..]
    );
    let pw = ["hun", "ter", "2024x"].concat();
    assert_eq!(
        s.clean(&format!("user admin with password {pw} for host")),
        "user admin with password <secret> for host"
    );
    // Ordinary prose stays.
    for line in [
        "password is incorrect for user admin",
        "token expired, please log in again",
        "Password reset requested for admin",
        "secret store unlocked",
        "api key rotated 3 days ago",
        "token bucket refill rate 100/s",
        "using token refresh2026 now",
    ] {
        assert_eq!(s.clean(line), line);
    }
}

#[test]
fn scrub_secret_split_across_lines() {
    let mut s = Scrubber::new();
    let pw = ["hun", "ter", "2xyzQ"].concat();
    // A key with no value at the end of a line: the next line's first
    // word is the value.
    assert_eq!(s.clean("db connect password="), "db connect password=");
    assert_eq!(s.clean(&format!("{pw} retry=3")), "<secret> retry=3");
    // A header cut after its scheme.
    let tok = fake_entropy();
    s.clean("curl -H Authorization: Bearer");
    assert_eq!(s.clean(&tok), "<secret>");
    // A value cut in the middle (the Forge `split_lines` shape behind a key).
    assert_eq!(s.clean(&format!("token={}", &tok[..16])), "token=<secret>");
    let t = s.clean(&format!("{} rest", &tok[16..]));
    assert_eq!(t, "<secret> rest");
    // The next line keeps its first word when it reads as a new log line.
    for next in [
        "Started Daily apt download activities.",
        "NetworkManager[801]: <info> state change",
        "2026-12-17T10:00:00Z level=info msg=ok",
        "user=admin level=info",
        "sshd[2211]: Accepted publickey for admin",
    ] {
        assert_eq!(s.clean(&format!("token={pw}")), "token=<secret>");
        assert_eq!(s.clean(next), next);
    }
    // A line that just ends in a redacted token does not carry over.
    assert_eq!(s.clean(&format!("session id {tok}")), "session id <secret>");
    assert_eq!(s.clean("Abc123 started"), "Abc123 started");
}

#[test]
fn scrub_verification_run_leaks() {
    // Leaks the Forge verification run for #767 still found.
    let mut s = Scrubber::new();
    let tok = fake_entropy();
    // HTTP Basic: base64 of `user:password`, after `API key:`.
    let basic = b64(["forge", "user:", "Ab12Cd34", "Ef56Gh78"]
        .concat()
        .as_bytes());
    assert_eq!(s.clean(&basic), "<secret>");
    let t = s.clean(&format!("Google Assistant API key: {basic} for admin"));
    assert_eq!(t, "Google Assistant API key: <secret> for admin");
    // `user:password@host` with no scheme, and a password with `/`.
    let t = s.clean(&format!(
        "pip install --index-url https://pypi.example.com/ alice:{tok}@pypi.example.com ok"
    ));
    assert!(!leaks(&t, &tok, 8), "{t}");
    assert!(t.contains("<cred>@pypi.example.com ok"), "{t}");
    let slashed = ["kBLYMuEj", "/", "xBb", "/", "n3YCcWrBmOkXq"].concat();
    let t = s.clean(&format!(
        "connect mysql://root:{slashed}@db.example.com/prod"
    ));
    assert_eq!(t, "connect mysql://<cred>@db.example.com/prod");
    let t = s.clean(&format!(
        "auth svc-backup:{slashed}@registry.example.com done"
    ));
    assert_eq!(t, "auth <cred>@registry.example.com done");
    // Base64 glued straight onto a JWT goes with it.
    let t = s.clean(&format!("{}/K6qq01tBkjKO1udm end", fake_jwt()));
    assert_eq!(t, "<jwt> end");
    // A look-alike token that reads as an e-mail address once folded.
    let t = s.clean(&format!("alice:{}@pypi.example.com", look_alike(&tok)));
    assert!(!t.contains("Zq8Xv2Lm"), "{t}");
    // A look-alike key block on one line, header split by spaces.
    let block = fake_key_block().replace('\n', "\\n");
    let t = s.clean(&format!("got {}", look_alike(&block)));
    assert_eq!(t, "got <private-key>");
    // Ordinary values stay.
    for line in [
        "GET https://example.org:8443/api/v1/items 200",
        "pulled lscr.io/linuxserver/radarr:5.2.6@sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
        "listening on host:8080 as admin",
        "time 10:30:45 user admin",
    ] {
        assert_eq!(s.clean(line), line);
    }
}

#[test]
fn untrusted_times_never_overflow() {
    // Debug builds panic on overflow, so reaching the end is the test.
    for (a, b) in [(i64::MIN, i64::MAX), (i64::MAX, i64::MIN), (0, i64::MIN)] {
        let _ = detect::heartbeat_overdue(a, 60_000, 3, b);
        let _ = detect::hour_of_day(a, i32::MAX);
        let _ = detect::minute_of_day(b, i32::MIN);
        let mut q = Silence::default();
        q.observe("t", a);
        q.observe("t", b);
        q.observe("t", b);
        let _ = q.quiet(a);
        let _ = q.quiet(b);
        let pts = [(a, 1.0), (b, 2.0), (0, 3.0)];
        if let Some(f) = detect::fit(&pts) {
            let _ = f.at(a);
            let _ = f.at(b);
        }
        let _ = detect::time_to_threshold(&pts, 10.0, b, 0.0);
        let map = DependencyMap::default();
        let mut g = IncidentGrouper::new(i64::MAX);
        g.ingest(
            &map,
            &Event::new("DV-1", Source::Journal, a, Severity::Error, "x"),
        );
        g.ingest(
            &map,
            &Event::new("DV-1", Source::Journal, b, Severity::Error, "x"),
        );
        let _ = g.close_stale(a);
        let _ = g.close_stale(b);
    }
    assert!(detect::heartbeat_overdue(i64::MIN, 60_000, 3, i64::MAX));
    assert!(!detect::heartbeat_overdue(i64::MAX, 60_000, 3, i64::MIN));
    assert_eq!(Dur(u64::MAX).ms(), i64::MAX);
    assert_eq!(Dur(90).ms(), 90_000);
}

#[test]
fn order_signature_hex_is_strict() {
    let json = serde_json::to_string(&sample_order()).expect("json");
    for bad in ["+f", "-1", "0g", " f", "f", r"\u00e9\u00e9"] {
        let j = json.replace("deadbeef", bad);
        assert!(
            serde_json::from_str::<Order>(&j).is_err(),
            "{bad:?} was accepted"
        );
    }
    let j = json.replace("deadbeef", "DEADbeef00");
    let o: Order = serde_json::from_str(&j).expect("mixed case hex is fine");
    assert_eq!(o.signature, vec![0xde, 0xad, 0xbe, 0xef, 0x00]);
}

// ---------------------------------------------------------------- Drain

#[test]
fn drain_groups_lines_into_one_template() {
    let mut d = Drain::default();
    let a = d.add("Failed password for invalid user admin from <ip4:1> port 52144 ssh2");
    assert_eq!(a.change, Change::New);
    let b = d.add("Failed password for invalid user oracle from <ip4:2> port 41022 ssh2");
    assert_eq!(b.change, Change::Updated);
    assert_eq!(
        b.template,
        "Failed password for invalid user <*> from <*> port <*> ssh2"
    );
    let c = d.add("Failed password for invalid user test from <ip4:9> port 1 ssh2");
    assert_eq!(c.change, Change::Unchanged);
    assert_eq!(c.id, b.id);
    assert_eq!(d.clusters().len(), 1);
    assert_eq!(d.clusters()[0].size, 3);
}

#[test]
fn drain_template_ids_are_stable_across_runs() {
    let lines = [
        "usb 2-1: USB disconnect, device number 3",
        "usb 2-1: new high-speed USB device number 4 using xhci_hcd",
        "EXT4-fs (sdb1): mounted filesystem with ordered data mode",
        "usb 3-2: USB disconnect, device number 7",
    ];
    let mut a = Drain::default();
    let mut b = Drain::default();
    let ra: Vec<String> = lines.iter().map(|l| a.add(l).id).collect();
    let rb: Vec<String> = lines.iter().map(|l| b.add(l).id).collect();
    assert_eq!(ra, rb);
    assert_eq!(
        ra[0], ra[3],
        "numbers are masked, so the two disconnects share a template"
    );
    assert_eq!(
        ra[0],
        drain::template_id("usb <*>-<*>: USB disconnect, device number <*>")
    );
}

#[test]
fn drain_masks_variables() {
    assert_eq!(drain::mask("pid 4242 at 0xdeadbeef"), "pid <*> at <*>");
    assert_eq!(
        drain::mask("disk 123e4567-e89b-12d3-a456-426614174000 at /mnt/media/tv ok"),
        "disk <*> at <*> ok"
    );
    assert_eq!(
        drain::mask("layer 9f86d081884c7d65 pulled"),
        "layer <*> pulled"
    );
    assert_eq!(
        drain::mask("from <ip6:3> and <ip4:many>"),
        "from <*> and <*>"
    );
    assert_eq!(drain::mask("version 1.2.3"), "version <*>");
}

#[test]
fn drain_masks_leading_time_prefixes() {
    // FT-1083: the same message with a different leading time is one line.
    let forms = [
        (
            "{} ERROR [sampling] Error reading BMS",
            "10:15:03",
            "23:36:55",
        ),
        (
            "{} ERROR [sampling] Error reading BMS",
            "10:15:03.123",
            "23:36:55.007",
        ),
        (
            "[{}] ERROR [sampling] Error reading BMS",
            "10:15:03",
            "23:36:55",
        ),
        (
            "{} [sampling] Error reading BMS",
            "10:15:03,456",
            "23:36:55,001",
        ),
        (
            "{} ERROR [sampling] Error reading BMS",
            "2026-12-18 10:15:03.123",
            "2026-12-19 23:36:55.987",
        ),
        (
            "{} ERROR [sampling] Error reading BMS",
            "2026-12-18T10:15:03Z",
            "2026-12-19T23:36:55+0100",
        ),
        (
            "{} host1 app: Error reading BMS",
            "Dec 18 10:15:03",
            "Jan  9 23:36:55",
        ),
        ("ERROR {} Error reading BMS", "10:15:03", "23:36:55"),
        ("[WARNING] {} Error reading BMS", "10:15:03.1", "23:36:55.9"),
    ];
    for (shape, a, b) in forms {
        let la = shape.replace("{}", a);
        let lb = shape.replace("{}", b);
        assert_eq!(drain::mask(&la), drain::mask(&lb), "{la} vs {lb}");
        assert!(drain::mask(&la).contains("<*>"), "{la}");
        let mut d = Drain::default();
        assert_eq!(d.add(&la).id, d.add(&lb).id, "{la} vs {lb}");
    }
    assert_eq!(drain::mask("10:15:03.123 ERROR boom"), "<*> ERROR boom");
    assert_eq!(drain::mask("Dec 18 10:15:03 host1 x"), "<*> host1 x");
}

#[test]
fn drain_mid_line_time_is_masked_as_a_duration() {
    // A time inside a message is not a prefix: it keeps its place in the
    // line and is masked by the clock-duration mask, the same as before.
    assert_eq!(drain::mask("job took 00:01:30"), "job took <*>");
    assert_eq!(
        drain::mask("10:15:03 job took 00:01:30 total"),
        "<*> job took <*> total"
    );
    // A bare number after the prefix is still a number, not eaten by it.
    assert_eq!(drain::mask("12:00:01 retry 3 of 5"), "<*> retry <*> of <*>");
}

#[test]
fn drain_state_round_trips() {
    let mut d = Drain::default();
    for l in [
        "Started Session 12 of User admin.",
        "Started Session 13 of User backupbot.",
        "Started Daily apt download activities.",
    ] {
        d.add(l);
    }
    let json = d.to_json().expect("json");
    let back = Drain::from_json(&json).expect("loads");
    assert_eq!(back, d);
    let mut back = back;
    let m = back.add("Started Session 99 of User someone.");
    assert_eq!(m.change, Change::Unchanged);
    assert_eq!(
        back.match_line("Started Session 7 of User other.")
            .map(|m| m.id),
        Some(m.id)
    );
}

#[test]
fn drain_refuses_bad_state() {
    assert!(Drain::from_json("{}").is_err());
    assert!(Drain::from_json("not json").is_err());
    let mut d = Drain::default();
    d.add("one line");
    let json = d.to_json().expect("json").replace("\"v\":1", "\"v\":99");
    assert!(Drain::from_json(&json).is_err());
    let mut d = Drain::default();
    d.add("one line");
    let json = d
        .to_json()
        .expect("json")
        .replace("\"clusters\":[0]", "\"clusters\":[5]");
    assert!(Drain::from_json(&json).is_err());
}

#[test]
fn drain_masks_files_quotes_durations_ips_and_sudo_commands() {
    // ffmpeg lines that differ only in the file, time and sizes
    let mut d = Drain::default();
    let a = d.add("ffmpeg -i \"/media/TV/Show One/Season 1/Show One S01E01.mkv\" -t 00:01:23.45 out.mp4 took 250ms size=1200kB");
    let b = d.add("ffmpeg -i \"/media/TV/Other Show/Season 3/Other Show S03E07.mkv\" -t 01:12:03.10 clip.mp4 took 9ms size=88MB");
    assert_eq!(a.id, b.id, "{} vs {}", a.template, b.template);
    assert_eq!(d.clusters().len(), 1);
    assert_eq!(d.clusters()[0].size, 2);
    // unquoted paths with spaces and a file extension
    assert_eq!(
        drain::mask("Transcoding /srv/media/My Movie (2001)/My Movie.mp4 now"),
        drain::mask("Transcoding /srv/media/Another Film/Another Film 2.mkv now")
    );
    // prose between a path and a later path is not swallowed (FT-1083)
    let a = drain::mask("open /var/log/syslog: Permission denied; see /etc/app.conf");
    let b = drain::mask("open /var/log/syslog: No space left on device; see /etc/app.conf");
    assert_ne!(a, b, "two reasons, two templates");
    assert!(
        !a.contains("/var") && !a.contains("app.conf") && a.contains("Permission denied"),
        "{a}"
    );
    assert!(b.contains("No space left on device"), "{b}");
    let c = drain::mask("read /srv/x: Input/output error, retry /srv/cfg.json");
    assert!(c.contains("Input/output error"), "{c}");
    // quoted strings, uuids, hex ids, ips with ports, durations
    assert_eq!(
        drain::mask("opened \"a b c\" for 'x y'"),
        "opened <*> for <*>"
    );
    assert_eq!(
        drain::mask("it's fine, don't worry"),
        "it's fine, don't worry"
    );
    assert_eq!(
        drain::mask("conn from 10.1.2.3:8096 took 12min"),
        "conn from <*> took <*>"
    );
    assert_eq!(
        drain::mask("container deadbeef01 started"),
        "container <*> started"
    );
    assert_eq!(drain::mask("album.flac and Cover.JPG"), "<*> and <*>");
    // the same unit name stays visible
    assert_eq!(
        drain::mask("Started jellyfin.service"),
        "Started jellyfin.service"
    );
    // sudo: everything after COMMAND= is dropped
    let s1 = drain::mask(
        "admin : TTY=pts/0 ; PWD=/home/admin ; USER=root ; COMMAND=/usr/bin/apt install foo bar",
    );
    let s2 = drain::mask(
        "admin : TTY=pts/3 ; PWD=/var/tmp ; USER=root ; COMMAND=/usr/bin/systemctl restart baz.service --now",
    );
    assert_eq!(s1, s2);
    assert!(s1.ends_with("COMMAND=<*>"), "{s1}");
}

#[test]
fn drain_cluster_limit_overflows_without_storing() {
    let mut d = Drain::new(DrainConfig {
        max_clusters: 2,
        ..DrainConfig::default()
    });
    d.add("alpha beta gamma");
    d.add("one two three four");
    let m = d.add("totally different line here now");
    assert_eq!(m.change, Change::Overflow);
    assert_eq!(d.clusters().len(), 2);
    assert_eq!(m.id, drain::template_id("totally different line here now"));
}

#[test]
fn drain_child_limit_and_long_and_empty_lines() {
    let mut d = Drain::new(DrainConfig {
        max_children: 2,
        ..DrainConfig::default()
    });
    for w in ["aa", "bb", "cc", "dd"] {
        d.add(&format!("{w} x y"));
    }
    assert!(d.clusters().len() <= 4);
    let e = d.add("");
    assert_eq!(e.template, "");
    let long: String = (0..10_000).map(|i| format!("w{} ", i % 50)).collect();
    let m = d.add(&long);
    assert!(m.template.split(' ').count() >= 128);
}

// ---------------------------------------------------------------- detectors

#[test]
fn hourly_rate_learns_and_flags() {
    let mut r = HourlyRate::default();
    assert_eq!(r.check("t-1", 21, 50), RateVerdict::Learning);
    for _ in 0..10 {
        r.observe("t-1", 21, 50);
        r.observe("t-1", 4, 2);
    }
    assert_eq!(r.check("t-1", 21, 52), RateVerdict::Normal);
    assert!(matches!(r.check("t-1", 4, 50), RateVerdict::Spike { .. }));
    assert!(matches!(r.check("t-1", 21, 0), RateVerdict::Drop { .. }));
    // Small numbers never count as a spike.
    assert_eq!(r.check("t-1", 4, 6), RateVerdict::Normal);
    assert!(matches!(
        r.check_and_observe("t-1", 4, 100),
        RateVerdict::Spike { .. }
    ));
}

#[test]
fn hour_and_minute_of_day() {
    // 1970-01-01 07:30 UTC is 00:30 at UTC-7.
    let t = (7 * 3600 + 30 * 60) * 1000;
    assert_eq!(detect::hour_of_day(t, -7 * 3600), 0);
    assert_eq!(detect::minute_of_day(t, -7 * 3600), 30);
    assert_eq!(detect::hour_of_day(-1, 0), 23);
}

#[test]
fn rarity_new_rare_common() {
    let mut r = Rarity::default();
    assert_eq!(r.observe("t-a"), RarityVerdict::New);
    assert_eq!(r.observe("t-a"), RarityVerdict::Rare { seen: 1 });
    for _ in 0..10 {
        r.observe("t-a");
    }
    assert_eq!(r.observe("t-a"), RarityVerdict::Common);
    assert_eq!(r.observe("t-b"), RarityVerdict::New);
    assert_eq!(r.seen("t-a"), 13);
}

#[test]
fn silence_finds_the_quiet_backup() {
    let mut s = Silence::default();
    let day = 86_400_000i64;
    for i in 0..10 {
        s.observe("t-backup", i * day);
        s.observe("t-chatty", i * day);
    }
    s.observe("t-chatty", 12 * day);
    assert!(s.quiet(10 * day).is_empty());
    let q = s.quiet(13 * day);
    assert_eq!(q.len(), 1);
    assert_eq!(q[0].template, "t-backup");
    assert_eq!(q[0].expected_gap_ms, day);
    // Seen too few times to be expected.
    let mut s = Silence::default();
    s.observe("t-rare", 0);
    assert!(s.quiet(100 * day).is_empty());
}

#[test]
fn trend_disk_full_in_three_days() {
    let day = 86_400_000i64;
    // 70% rising 5 points a day.
    let pts: Vec<(i64, f64)> = (0..5).map(|i| (i * day, 70.0 + 5.0 * i as f64)).collect();
    // 70, 75, 80, 85, 90: 5 a day; at day 4 it is 90; 100 in 2 days.
    match detect::time_to_threshold(&pts, 100.0, 4 * day, 0.6) {
        TrendVerdict::Rising { eta_ms, .. } => assert!((eta_ms - 2 * day).abs() < 1000, "{eta_ms}"),
        v => panic!("{v:?}"),
    }
    let f = detect::fit(&pts).expect("fit");
    assert!((f.r2 - 1.0).abs() < 1e-9);
    assert_eq!(
        detect::time_to_threshold(&pts, 80.0, 4 * day, 0.6),
        TrendVerdict::AlreadyAbove
    );
    let flat: Vec<(i64, f64)> = (0..5).map(|i| (i * day, 50.0)).collect();
    assert_eq!(
        detect::time_to_threshold(&flat, 100.0, 4 * day, 0.6),
        TrendVerdict::NotRising
    );
    assert_eq!(
        detect::time_to_threshold(&pts[..2], 100.0, 0, 0.6),
        TrendVerdict::Unknown
    );
    let same_time = [(0, 1.0), (0, 2.0), (0, 3.0)];
    assert!(detect::fit(&same_time).is_none());
    let with_nan = [(0, 1.0), (1000, f64::NAN), (2000, 3.0), (3000, 4.0)];
    assert_eq!(detect::fit(&with_nan).map(|f| f.n), Some(3));
}

#[test]
fn cusum_finds_creeping_read_errors() {
    let mut c = Cusum::new(0.5, 4.0, 10, 1.0);
    for _ in 0..10 {
        assert!(c.update(2.0).is_none());
    }
    assert_eq!(c.baseline(), Some(2.0));
    let mut fired = None;
    for i in 0..20 {
        if let Some(cp) = c.update(4.0) {
            fired = Some((i, cp));
            break;
        }
    }
    let (_, cp) = fired.expect("an upward change");
    assert_eq!(cp.direction, Direction::Up);
    let mut c = Cusum::new(0.5, 4.0, 5, 1.0);
    for _ in 0..5 {
        c.update(10.0);
    }
    let down = (0..20).find_map(|_| c.update(7.0));
    assert_eq!(down.map(|d| d.direction), Some(Direction::Down));
    assert!(c.update(f64::NAN).is_none());
}

#[test]
fn heartbeat_overdue_after_misses() {
    assert!(!detect::heartbeat_overdue(0, 60_000, 3, 180_000));
    assert!(detect::heartbeat_overdue(0, 60_000, 3, 180_001));
    assert!(detect::heartbeat_overdue(0, 0, 0, 2));
}

#[test]
fn findings_become_events() {
    let e = Finding::Trend {
        metric: "disk_used_pct".into(),
        subject: "/mnt/media".into(),
        threshold: 100.0,
        eta_ms: 3 * 86_400_000,
    }
    .to_event("DV-4", 1000);
    assert_eq!(e.source, Source::Metrics);
    assert_eq!(e.field("detector"), Some("trend"));
    assert_eq!(e.field("eta_s"), Some("259200"));
    assert!(e.message.contains("3.0d"), "{}", e.message);
    let e = Finding::Change {
        metric: "smart_reallocated".into(),
        subject: "sdb".into(),
        point: detect::ChangePoint {
            direction: Direction::Up,
            index: 3,
            baseline: 0.0,
        },
    }
    .to_event("DV-13", 0);
    assert_eq!(e.field("direction"), Some("up"));
    let e = Finding::Rate {
        template: "t-1".into(),
        verdict: RateVerdict::Spike {
            expected: 2.0,
            z: 9.0,
        },
        observed: 40,
    }
    .to_event("DV-13", 0);
    assert_eq!(e.field("kind"), Some("spike"));
    assert!(e.check().is_ok());
}

// ---------------------------------------------------------------- wire

fn sample_event() -> Event {
    Event::new(
        "DV-13",
        Source::Kmsg,
        1_797_000_000_000,
        Severity::Error,
        "usb 2-1: USB disconnect, device number 3",
    )
    .with_template("t-0123456789abcdef")
    .with_field("uuid", "0000-TEST")
}

#[test]
fn event_round_trips_and_checks() {
    let e = sample_event();
    let json = serde_json::to_string(&e).expect("json");
    assert!(json.contains("\"v\":1"));
    assert!(json.contains("\"source\":\"kmsg\""));
    let back: Event = serde_json::from_str(&json).expect("back");
    assert_eq!(back, e);
    assert!(e.check().is_ok());
    let mut bad = e.clone();
    bad.v = 2;
    assert!(bad.check().is_err());
    let mut bad = e.clone();
    bad.message = "x".repeat(20_000);
    assert!(bad.check().is_err());
    let mut bad = e.clone();
    bad.count = 0;
    assert!(bad.check().is_err());
    let mut bad = e.clone();
    bad.device = "DV\n13".into();
    assert!(bad.check().is_err());
    let mut bad = e;
    for i in 0..70 {
        bad.fields.insert(format!("k{i}"), "v".into());
    }
    assert!(bad.check().is_err());
}

#[test]
fn fingerprint_depends_on_template_and_unit() {
    let a = Event::new("DV-1", Source::Systemd, 0, Severity::Error, "x").with_unit("a.service");
    let b = Event::new("DV-1", Source::Systemd, 99, Severity::Error, "x").with_unit("a.service");
    let c = Event::new("DV-1", Source::Systemd, 0, Severity::Error, "x").with_unit("b.service");
    assert_eq!(a.fingerprint, b.fingerprint, "time is not part of it");
    assert_ne!(a.fingerprint, c.fingerprint);
    assert!(a.fingerprint.starts_with("fp-"));
}

#[test]
fn source_names_and_kernel_alias() {
    let s: Source = serde_json::from_str("\"kernel\"").expect("alias");
    assert_eq!(s, Source::Kmsg);
    for s in Source::ALL {
        assert_eq!(Source::parse(s.as_str()), Some(s));
    }
    assert_eq!(Source::parse("nope"), None);
    assert_eq!(Severity::from_syslog(0), Severity::Critical);
    assert_eq!(Severity::from_syslog(3), Severity::Error);
    assert_eq!(Severity::from_syslog(9), Severity::Debug);
}

fn sample_order() -> Order {
    Order {
        v: 1,
        id: "ord-1".into(),
        device: "DV-13".into(),
        issued_ms: 1000,
        expires_ms: 61_000,
        playbook: "unit_failed".into(),
        would_have: Some("wh-1".into()),
        mode: Mode::Enforce,
        actions: vec![Step::new("restart_unit", &["jellyfin.service"])],
        nonce: "n-42".into(),
        signature: vec![0xde, 0xad, 0xbe, 0xef],
    }
}

#[test]
fn order_signed_payload_is_canonical_and_excludes_signature() {
    let o = sample_order();
    let p = o.signed_payload().expect("payload");
    assert!(p.starts_with(b"kora-order/1\n"));
    let body = std::str::from_utf8(&p[13..]).expect("utf8");
    assert_eq!(
        body,
        r#"{"v":1,"id":"ord-1","device":"DV-13","issued_ms":1000,"expires_ms":61000,"playbook":"unit_failed","would_have":"wh-1","mode":"enforce","actions":[{"verb":"restart_unit","args":["jellyfin.service"]}],"nonce":"n-42"}"#
    );
    let mut o2 = o.clone();
    o2.signature = vec![1, 2, 3];
    assert_eq!(o2.signed_payload().expect("payload"), p);
    let mut o3 = o.clone();
    o3.nonce = "n-43".into();
    assert_ne!(o3.signed_payload().expect("payload"), p);
    let json = serde_json::to_string(&o).expect("json");
    assert!(json.contains("\"signature\":\"deadbeef\""));
    let back: Order = serde_json::from_str(&json).expect("back");
    assert_eq!(back, o);
    assert!(serde_json::from_str::<Order>(&json.replace("deadbeef", "xyz")).is_err());
}

#[test]
fn order_device_check() {
    let o = sample_order();
    assert!(o.check("DV-13", 2000).is_ok());
    assert!(o.check("DV-4", 2000).is_err(), "other device");
    assert!(o.check("DV-13", 70_000).is_err(), "expired");
    let mut w = o.clone();
    w.mode = Mode::Warn;
    assert!(w.check("DV-13", 2000).is_err(), "warn orders never run");
    let mut bad = o.clone();
    bad.actions = vec![Step::new("sh", &["-c", "rm -rf /"])];
    assert!(bad.check("DV-13", 2000).is_err(), "verb off the allowlist");
    let mut bad = o.clone();
    bad.actions = vec![Step::new("restart_unit", &["x; rm -rf /"])];
    assert!(bad.check("DV-13", 2000).is_err(), "unsafe argument");
    let mut bad = o;
    bad.actions.clear();
    assert!(bad.check("DV-13", 2000).is_err());
}

#[test]
fn safe_args() {
    for ok in [
        "jellyfin.service",
        "/mnt/media",
        "getty@tty1.service",
        "0000-TEST",
        "5m",
        "a=b,c",
    ] {
        assert!(safe_arg(ok), "{ok}");
    }
    for bad in [
        "",
        "-rf",
        "a b",
        "a;b",
        "$(x)",
        "`x`",
        "a\nb",
        "../etc",
        "<blocked>",
        "a|b",
        "a&b",
        "x'y",
        "x\"y",
    ] {
        assert!(!safe_arg(bad), "{bad:?}");
    }
    assert!(!safe_arg(&"a".repeat(300)));
}

#[test]
fn heartbeat_checks() {
    let mut hb = Heartbeat {
        v: 1,
        device: "DV-13".into(),
        time_ms: 0,
        seq: 7,
        tentacle_version: "0.1.0".into(),
        interval_ms: 60_000,
        uptime_s: 100,
        spool_depth: 0,
        spool_dropped: 0,
        collectors: Default::default(),
    };
    assert!(hb.check().is_ok());
    let json = serde_json::to_string(&hb).expect("json");
    assert_eq!(serde_json::from_str::<Heartbeat>(&json).expect("back"), hb);
    hb.interval_ms = 0;
    assert!(hb.check().is_err());
    hb.interval_ms = 1;
    hb.v = 9;
    assert!(hb.check().is_err());
}

#[test]
fn would_have_ready_and_round_trip() {
    let e = sample_event();
    let mut w = WouldHave {
        v: WOULD_HAVE_V,
        id: "wh-1".into(),
        device: "DV-13".into(),
        playbook: "usb_drive_dropped".into(),
        mode: Mode::Warn,
        at_ms: 0,
        key: "uuid=0000-TEST".into(),
        urgency: Urgency::Urgent,
        explain: "x".into(),
        trigger: Evidence::of(&e),
        preconditions: vec![Precondition {
            check: "mount_missing:/mnt/media".into(),
            outcome: CheckOutcome::Passed,
        }],
        actions: vec![Step::new("mount", &["/mnt/media"])],
        expected: "mounted".into(),
        attempt: 1,
        escalated: false,
        blocked: vec![],
        notes: vec![],
    };
    assert!(w.ready());
    let json = serde_json::to_string(&w).expect("json");
    assert!(json.contains("\"mode\":\"warn\""));
    assert_eq!(serde_json::from_str::<WouldHave>(&json).expect("back"), w);
    w.preconditions[0].outcome = CheckOutcome::NotRun;
    assert!(!w.ready());
}

// ---------------------------------------------------------------- incidents

const NUC_MAP: &str = r#"
[node.media_drive]
kind  = "drive"
match = ["uuid=0000-TEST", "label=media"]
feeds = ["media_mount"]
roles = ["media_drive"]

[node.media_mount]
kind  = "mount"
match = ["mount=/mnt/media", "unit=mnt-media.mount"]
feeds = ["jellyfin", "sonarr", "radarr"]

[node.jellyfin]
kind  = "service"
match = ["unit=jellyfin.service"]

[node.sonarr]
kind  = "container"
match = ["container=sonarr"]

[node.radarr]
kind  = "container"
match = ["container=radarr"]

[node.router]
kind  = "network"
match = ["probe=gateway"]
"#;

#[test]
fn dependency_map_parses_and_refuses_bad_maps() {
    let m = DependencyMap::parse(NUC_MAP).expect("map");
    assert_eq!(m.names().count(), 6);
    assert!(m.downstream("media_drive").contains("jellyfin"));
    assert!(m.upstream("sonarr").contains("media_drive"));
    assert!(m.related("jellyfin", "sonarr"));
    assert!(!m.related("jellyfin", "router"));
    assert_eq!(
        m.common_upstream(&["jellyfin", "sonarr"]).as_deref(),
        Some("media_mount")
    );
    assert!(DependencyMap::parse("[node.a]\nkind = \"x\"\nfeeds = [\"b\"]\n").is_err());
    assert!(
        DependencyMap::parse(
            "[node.a]\nkind = \"x\"\nfeeds = [\"b\"]\n[node.b]\nkind = \"x\"\nfeeds = [\"a\"]\n"
        )
        .is_err(),
        "cycle"
    );
    assert!(DependencyMap::parse("[node.a]\nkind = \"x\"\nmatch = [\"nofield\"]\n").is_err());
    assert!(DependencyMap::parse("[node.a]\nkind = \"x\"\nbogus = 1\n").is_err());
}

fn ev(src: Source, t: i64, msg: &str) -> Event {
    Event::new("DV-13", src, t, Severity::Error, msg)
}

#[test]
fn usb_drop_and_follow_on_errors_are_one_incident() {
    let map = DependencyMap::parse(NUC_MAP).expect("map");
    let mut g = IncidentGrouper::new(30 * 60_000);
    let drop = ev(
        Source::Kmsg,
        1000,
        "usb 2-1: USB disconnect, device number 3",
    )
    .with_field("uuid", "0000-TEST");
    let mount = ev(
        Source::Systemd,
        2000,
        "Failed to mount mnt-media.mount - /mnt/media.",
    )
    .with_unit("mnt-media.mount");
    let jf = ev(
        Source::Journal,
        3000,
        "Error: file not found /mnt/media/tv/x.mkv",
    )
    .with_unit("jellyfin.service");
    let son = ev(Source::Docker, 4000, "sonarr: episode file missing").with_container("sonarr");
    let id = g.ingest(&map, &drop).id.clone();
    for e in [&mount, &jf, &son] {
        assert_eq!(g.ingest(&map, e).id, id);
    }
    assert_eq!(g.open().len(), 1);
    let inc = &g.open()[0];
    assert_eq!(inc.cause.node.as_deref(), Some("media_drive"));
    assert_eq!(inc.cause.fingerprint, drop.fingerprint);
    assert_eq!(inc.count, 4);
    assert_eq!(inc.events.len(), 4);
    // Unrelated: the router.
    let net = ev(Source::Network, 5000, "gateway probe failed").with_field("probe", "gateway");
    assert_ne!(g.ingest(&map, &net).id, id);
    assert_eq!(g.open().len(), 2);
}

#[test]
fn cause_moves_upstream_when_the_drive_event_arrives_late() {
    let map = DependencyMap::parse(NUC_MAP).expect("map");
    let mut g = IncidentGrouper::new(60_000);
    let jf = ev(Source::Journal, 1000, "file not found").with_unit("jellyfin.service");
    let son = ev(Source::Docker, 1500, "missing").with_container("sonarr");
    g.ingest(&map, &jf);
    let inc = g.ingest(&map, &son).clone();
    assert_eq!(
        inc.cause.suspect.as_deref(),
        Some("media_mount"),
        "siblings point at the mount"
    );
    let drop = ev(Source::Kmsg, 2000, "usb disconnect").with_field("label", "media");
    let inc = g.ingest(&map, &drop).clone();
    assert_eq!(inc.cause.node.as_deref(), Some("media_drive"));
    assert_eq!(inc.cause.suspect, None);
    assert_eq!(inc.opened_ms, 1000);
}

#[test]
fn duplicates_merge_and_windows_close() {
    let map = DependencyMap::parse(NUC_MAP).expect("map");
    let mut g = IncidentGrouper::new(10_000);
    let a = ev(Source::Journal, 0, "weird thing");
    let mut b = ev(Source::Journal, 5000, "weird thing");
    b.count = 9;
    g.ingest(&map, &a);
    let inc = g.ingest(&map, &b).clone();
    assert_eq!(inc.count, 10);
    assert_eq!(inc.events.len(), 1);
    assert_eq!(inc.events[0].count, 10);
    // After the window, the same thing opens a new incident.
    let c = ev(Source::Journal, 30_000, "weird thing");
    assert_ne!(g.ingest(&map, &c).id, inc.id);
    let closed = g.close_stale(30_000);
    assert_eq!(closed.len(), 1);
    assert!(closed[0].closed);
    assert_eq!(g.open().len(), 1);
    // Another device never joins.
    let other = Event::new(
        "DV-4",
        Source::Journal,
        30_000,
        Severity::Error,
        "weird thing",
    );
    assert_eq!(g.ingest(&map, &other).device, "DV-4");
    assert_eq!(g.open().len(), 2);
}

#[test]
fn roles_come_from_the_node_and_upstream() {
    let map = DependencyMap::parse(NUC_MAP).expect("map");
    let e = ev(Source::Kmsg, 0, "x").with_field("uuid", "0000-TEST");
    assert!(map.roles_for(&e).contains("media_drive"));
    let e = ev(Source::Journal, 0, "x").with_unit("jellyfin.service");
    assert!(
        map.roles_for(&e).contains("media_drive"),
        "jellyfin sits on the media drive"
    );
    let e = ev(Source::Journal, 0, "x");
    assert!(map.roles_for(&e).is_empty());
}

// ---------------------------------------------------------------- update policy

const NUC_POLICY: &str = r#"
[updates.nuc]
window        = "02:00-06:00 America/Phoenix"
idle_when     = { psi_cpu_some_avg60_below = 10, psi_io_some_avg60_below = 10, no_jellyfin_playback_for = "30m" }
security      = { deadline = "3d" }          # escalate if no idle slot in 3 days
normal        = { every = "weekly" }
reboot        = "window"                      # allowed in the window once trusted (warn until then)
containers    = { pull = "weekly", recreate = "window", rollback_if_unhealthy = "5m" }
abort_if      = ["simulation_removes_packages", "battery_below_50", "metered_network"]
"#;

fn idle_inputs() -> UpdateInputs {
    UpdateInputs {
        now_ms: 10 * 86_400_000,
        local_minute: 3 * 60,
        psi_cpu: Some(2.0),
        psi_io: Some(1.5),
        psi_memory: None,
        last_playback_ms: Some(10 * 86_400_000 - 3_600_000),
        jellyfin_known: true,
        ..UpdateInputs::default()
    }
}

#[test]
fn update_policy_parses_the_design_example() {
    let p = policy::parse(NUC_POLICY).expect("policy");
    assert_eq!(p.len(), 1);
    let p = &p[0];
    assert_eq!(p.name, "nuc");
    assert_eq!(p.window.start_min, 120);
    assert_eq!(p.window.end_min, 360);
    assert_eq!(p.window.zone, "America/Phoenix");
    assert_eq!(p.security_deadline, Dur(3 * 86_400));
    assert_eq!(p.reboot, RebootMode::Window);
    assert_eq!(p.abort_if.len(), 3);
    assert_eq!(
        p.containers.as_ref().map(|c| c.rollback_if_unhealthy),
        Some(Dur(300))
    );
}

#[test]
fn update_policy_decides() {
    let p = &policy::parse(NUC_POLICY).expect("policy")[0];
    assert_eq!(
        p.decide(&idle_inputs()),
        UpdateDecision::Go {
            reboot: RebootMode::Window
        }
    );

    let mut i = idle_inputs();
    i.local_minute = 12 * 60;
    assert!(matches!(p.decide(&i), UpdateDecision::Wait { .. }));

    let mut i = idle_inputs();
    i.last_playback_ms = Some(i.now_ms - 60_000);
    let UpdateDecision::Wait { reasons } = p.decide(&i) else {
        panic!("someone is watching");
    };
    assert!(reasons[0].contains("Jellyfin"));

    let mut i = idle_inputs();
    i.psi_io = None;
    assert!(
        matches!(p.decide(&i), UpdateDecision::Wait { .. }),
        "unknown is never idle"
    );
    let mut i = idle_inputs();
    i.jellyfin_known = false;
    assert!(matches!(p.decide(&i), UpdateDecision::Wait { .. }));
    let mut i = idle_inputs();
    i.psi_cpu = Some(f64::NAN);
    assert!(matches!(p.decide(&i), UpdateDecision::Wait { .. }));

    let mut i = idle_inputs();
    i.simulation_removes_packages = true;
    assert!(matches!(p.decide(&i), UpdateDecision::Abort { .. }));
    let mut i = idle_inputs();
    i.battery_pct = Some(40);
    assert!(matches!(p.decide(&i), UpdateDecision::Abort { .. }));
    let mut i = idle_inputs();
    i.metered = true;
    assert!(matches!(p.decide(&i), UpdateDecision::Abort { .. }));

    // Busy for more than 3 days with a security update waiting: tell Flynn.
    let mut i = idle_inputs();
    i.psi_cpu = Some(80.0);
    i.security_pending_since_ms = Some(i.now_ms - 4 * 86_400_000);
    assert!(matches!(p.decide(&i), UpdateDecision::Escalate { .. }));
    i.security_pending_since_ms = Some(i.now_ms - 86_400_000);
    assert!(matches!(p.decide(&i), UpdateDecision::Wait { .. }));
}

#[test]
fn update_policy_refuses_bad_input() {
    for bad in [
        "[updates.x]\nwindow = \"2-6\"\n",
        "[updates.x]\nwindow = \"02:00-06:00\"\n",
        "[updates.x]\nwindow = \"02:00-02:00 UTC\"\n",
        "[updates.x]\nwindow = \"25:00-06:00 UTC\"\n",
        "[updates.x]\nwindow = \"02:00-06:00 UTC\"\nabort_if = [\"full_moon\"]\n",
        "[updates.x]\nwindow = \"02:00-06:00 UTC\"\nabort_if = [\"battery_below_200\"]\n",
        "[updates.x]\nwindow = \"02:00-06:00 UTC\"\nidle_when = { psi_cpu_some_avg60_below = 500 }\n",
        "[updates.x]\nwindow = \"02:00-06:00 UTC\"\nreboot = \"whenever\"\n",
        "[updates.x]\nwindow = \"02:00-06:00 UTC\"\nsurprise = 1\n",
        "[updates.x]\nwindow = \"02:00-06:00 UTC\"\nsecurity = { deadline = \"9999d\" }\n",
    ] {
        assert!(policy::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn windows_wrap_past_midnight() {
    let w = Window::parse("22:00-04:00 UTC").expect("window");
    assert!(w.contains(23 * 60));
    assert!(w.contains(60));
    assert!(!w.contains(12 * 60));
    assert!(!w.contains(4 * 60));
    let w = Window::parse("02:00-06:00 America/Phoenix").expect("window");
    assert!(w.contains(120) && w.contains(359) && !w.contains(360) && !w.contains(119));
}

// ---------------------------------------------------------------- maintenance

fn nuc_flow() -> maintenance::Flow {
    kora_core::pack::flows()
        .expect("flows")
        .into_iter()
        .find(|f| f.name == "nuc_media")
        .expect("nuc_media")
}

fn all_running() -> BTreeSet<String> {
    [
        "qbittorrent",
        "sonarr",
        "radarr",
        "bazarr",
        "gluetun",
        "prowlarr",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

#[test]
fn nuc_media_flow_quiesces_then_brings_back_in_order() {
    let ex = nuc_flow().expand(&all_running());
    assert!(ex.skipped.is_empty());
    let s: Vec<String> = ex.steps.iter().map(|s| s.to_string()).collect();
    let pos = |x: &str| {
        s.iter()
            .position(|y| y == x)
            .unwrap_or_else(|| panic!("{x} missing: {s:?}"))
    };
    // Quiesce order: torrents paused, arrs stopped (after imports), qBittorrent, Gluetun last.
    assert!(pos("pause_torrents:qbittorrent") < pos("verify:torrents_paused:qbittorrent"));
    assert!(pos("verify:torrents_paused:qbittorrent") < pos("wait_imports_idle:sonarr:10m"));
    assert!(pos("wait_imports_idle:sonarr:10m") < pos("stop_container:sonarr"));
    assert!(pos("stop_container:bazarr") < pos("stop_container:qbittorrent"));
    assert!(pos("stop_container:qbittorrent") < pos("stop_container:gluetun"));
    // Update after quiesce, reboot last in the update.
    assert!(pos("stop_container:gluetun") < pos("apt_simulate"));
    assert!(pos("apt_simulate") < pos("verify:simulation_clean"));
    assert!(pos("verify:simulation_clean") < pos("apt_upgrade"));
    assert!(pos("apt_upgrade") < pos("reboot_if_needed"));
    // Bring back in dependency order, each verified before the next.
    assert!(pos("reboot_if_needed") < pos("verify:mount_present:/mnt/media"));
    assert!(pos("verify:mount_present:/mnt/media") < pos("container_recreate:gluetun"));
    assert!(pos("verify:vpn_healthy:gluetun") < pos("verify:vpn_leak_free:gluetun"));
    assert!(pos("verify:vpn_leak_free:gluetun") < pos("container_recreate:qbittorrent"));
    assert!(pos("verify:container_healthy:qbittorrent") < pos("resume_torrents:qbittorrent"));
    assert!(pos("resume_torrents:qbittorrent") < pos("container_recreate:prowlarr"));
    assert!(pos("verify:http_ok:prowlarr") < pos("container_recreate:sonarr"));
    assert!(pos("verify:http_ok:bazarr") < pos("start_unit:jellyfin.service"));
    assert_eq!(
        s.last().map(String::as_str),
        Some("verify:jellyfin_stream_ok")
    );
    // Jellyfin is never stopped.
    assert!(
        !s.iter()
            .any(|x| x.contains("stop") && x.contains("jellyfin"))
    );
    // Every step is on the allowlist.
    for st in &ex.steps {
        assert!(
            kora_core::playbook::ACTION_VERBS.contains(&st.verb.as_str()),
            "{st}"
        );
    }
}

#[test]
fn nuc_media_flow_respects_switches_turned_off() {
    // Downloads are off on purpose: only Gluetun and Prowlarr were running.
    let running: BTreeSet<String> = ["gluetun", "prowlarr"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let ex = nuc_flow().expand(&running);
    let s: Vec<String> = ex.steps.iter().map(|s| s.to_string()).collect();
    for off in ["qbittorrent", "sonarr", "radarr", "bazarr"] {
        assert!(
            !s.iter().any(|x| x.contains(off)),
            "{off} must stay off: {s:?}"
        );
    }
    assert!(s.contains(&"container_recreate:gluetun".to_string()));
    assert!(s.contains(&"container_recreate:prowlarr".to_string()));
    assert!(s.contains(&"start_unit:jellyfin.service".to_string()));
    assert!(
        ex.skipped
            .iter()
            .any(|n| n.contains("qbittorrent was not running"))
    );
}

#[test]
fn maintenance_flows_refuse_bad_steps() {
    for bad in [
        "[[maintenance.x.quiesce]]\nname = \"a\"\nsteps = [\"sh:rm\"]\n",
        "[[maintenance.x.quiesce]]\nname = \"a\"\nsteps = [\"stop_container:{name}\"]\n",
        "[[maintenance.x.quiesce]]\nname = \"a\"\nsteps = [\"run_maintenance:x\"]\n",
        "[[maintenance.x.quiesce]]\nname = \"a\"\nverify = \"made_up_check\"\n",
        "[[maintenance.x.quiesce]]\nname = \"a\"\n",
        "[[maintenance.x.quiesce]]\nname = \"a\"\nsteps = [\"stop_container:a b\"]\n",
        "[[maintenance.x.quiesce]]\nname = \"a\"\nsteps = [\"apt_upgrade\"]\nonly_if_running = \"a;b\"\n",
    ] {
        assert!(maintenance::parse(bad).is_err(), "{bad}");
    }
}

// ---------------------------------------------------------------- durations and globs

#[test]
fn durations() {
    assert_eq!(Dur::parse("30s"), Ok(Dur(30)));
    assert_eq!(Dur::parse("15m"), Ok(Dur(900)));
    assert_eq!(Dur::parse("1h"), Ok(Dur(3600)));
    assert_eq!(Dur::parse("3d"), Ok(Dur(259_200)));
    assert_eq!(Dur::parse("2w"), Ok(Dur(1_209_600)));
    assert_eq!(Dur::parse("90"), Ok(Dur(90)));
    for bad in [
        "",
        "m",
        "5y",
        "-5m",
        "1.5h",
        "999999999999999999999d",
        "400d",
        "5 m",
    ] {
        assert!(Dur::parse(bad).is_err(), "{bad}");
    }
    assert_eq!(Dur(900).to_string(), "15m");
    assert_eq!(Dur(86_400).to_string(), "1d");
    assert_eq!(Dur(61).to_string(), "61s");
    assert_eq!(Dur(0).to_string(), "0s");
}

#[test]
fn globs() {
    assert!(glob::matches(
        "usb * USB disconnect*",
        "usb 2-1: USB disconnect, device number 3"
    ));
    assert!(!glob::matches(
        "usb * USB disconnect*",
        "usb 2-1: new USB device"
    ));
    assert!(glob::matches("*", ""));
    assert!(glob::matches("a?c", "abc"));
    assert!(!glob::matches("a?c", "ac"));
    assert!(glob::matches("*.service", "jellyfin.service"));
    assert!(!glob::matches("", "x"));
    // Worst case stays quick.
    let text = "a".repeat(16 * 1024);
    let pat = format!("{}b", "*a".repeat(30));
    assert!(!glob::matches(&pat, &text));
}
