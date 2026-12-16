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
fn drain_state_round_trips() {
    let mut d = Drain::default();
    for l in [
        "Started Session 12 of User admin.",
        "Started Session 13 of User backupbot.",
        "Started Daily apt download activities.",
    ] {
        d.add(l);
    }
    let json = d.to_json();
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
    let json = d.to_json().replace("\"v\":1", "\"v\":99");
    assert!(Drain::from_json(&json).is_err());
    let mut d = Drain::default();
    d.add("one line");
    let json = d.to_json().replace("\"clusters\":[0]", "\"clusters\":[5]");
    assert!(Drain::from_json(&json).is_err());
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
    let p = o.signed_payload();
    assert!(p.starts_with(b"kora-order/1\n"));
    let body = std::str::from_utf8(&p[13..]).expect("utf8");
    assert_eq!(
        body,
        r#"{"v":1,"id":"ord-1","device":"DV-13","issued_ms":1000,"expires_ms":61000,"playbook":"unit_failed","would_have":"wh-1","mode":"enforce","actions":[{"verb":"restart_unit","args":["jellyfin.service"]}],"nonce":"n-42"}"#
    );
    let mut o2 = o.clone();
    o2.signature = vec![1, 2, 3];
    assert_eq!(o2.signed_payload(), p);
    let mut o3 = o.clone();
    o3.nonce = "n-43".into();
    assert_ne!(o3.signed_payload(), p);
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
