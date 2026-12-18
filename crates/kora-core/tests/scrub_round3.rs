//! Scrubber leak fixes, round 3 (FT-824): AWS keys in every context, a secret
//! at the input cap, and a secret split over adjacent lines. Every secret
//! here is a synthetic canary (the AWS documentation example values or random
//! looking text made up for the test).

use kora_core::scrub::{ScrubConfig, Scrubber};

const AKID: &str = "AKIAIOSFODNN7EXAMPLE";
const ASID: &str = "ASIAIOSFODNN7EXAMPLE";
const AWS_SECRET: &str = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";
const B64: &str = "Qm9yZ3VuMzdhYkNkRWZHUUJDZGVmMTIzNDU2";

fn clean(line: &str) -> String {
    Scrubber::new().clean(line)
}

fn clean_lines(lines: &[&str]) -> Vec<String> {
    let mut s = Scrubber::new();
    lines.iter().map(|l| s.clean(l)).collect()
}

// ---------------------------------------------------------------- AWS

#[test]
fn aws_key_ids_go_in_every_context() {
    for id in [AKID, ASID] {
        for line in [
            format!("key {id} end"),
            format!("AccessKey={id} other"),
            format!("config: access={id}&region=us-east-1"),
            format!("mysql://svc:{id}@db.example:3306/app"),
            format!("Authorization: Bearer {id}"),
            format!("\"headers\":{{\"authorization\":\"Bearer {id}\"}}"),
            format!("login --user svc -p {id}"),
            format!("password={id}"),
            format!("{{\"msg\":\"{{\\\"password\\\":\\\"{id}\\\"}}\"}}"),
        ] {
            let out = clean(&line);
            assert!(!out.contains(&id[4..]), "{line} -> {out}");
            assert!(!out.contains(id), "{line} -> {out}");
        }
    }
}

#[test]
fn aws_key_id_glued_to_a_longer_token_goes_whole() {
    // A prefix typed in front of the id (`AKIA` + `AKIA...`).
    let out = clean(&format!("\"Value\":\"AKIA{AKID}\""));
    assert!(!out.contains("IOSFODNN"), "{out}");
    // An id prefix in front of hex or base64 text.
    let hex = "d21369c17d9e21a4e62173f34cef0af8f8432ed0";
    let out = clean(&format!("id AKIA{hex} end"));
    assert!(!out.contains("d21369c1"), "{out}");
    assert!(out.ends_with(" end"), "{out}");
    let out = clean("v AKIAALnCw3L6aFLa75p7m7yk5jcsmqdQLJRonJQ+VttkTudEH8I x");
    assert!(!out.contains("VttkTud"), "{out}");
}

#[test]
fn a_long_capitalised_word_with_an_id_prefix_stays() {
    let t = "region ASIAPACIFICREGIONNAMES set";
    assert_eq!(clean(t), t);
}

#[test]
fn aws_secret_key_goes_near_an_id_or_the_word_aws() {
    let out = clean(&format!("aws key {AKID} secret {AWS_SECRET} ok"));
    assert!(
        !out.contains(AWS_SECRET) && !out.contains("EXAMPLEKEY"),
        "{out}"
    );
    let out = clean(&format!("aws_secret_access_key = {AWS_SECRET}"));
    assert!(!out.contains("EXAMPLEKEY"), "{out}");
    let out = clean(&format!("using aws creds, key {AWS_SECRET} loaded"));
    assert!(!out.contains("EXAMPLEKEY"), "{out}");
    // The key on the line after the id.
    let out = clean_lines(&[AKID, &format!("secret {AWS_SECRET} ok")]);
    assert!(!out[1].contains("EXAMPLEKEY"), "{out:?}");
    // Not near anything about AWS: the run is left to the other rules.
    let out = clean(&format!("note {AWS_SECRET} ok"));
    assert!(out.starts_with("note ") && out.ends_with(" ok"), "{out}");
}

// ---------------------------------------------------------------- the cap

fn at_the_cap(secret: &str, before: usize) -> String {
    // Filler of benign fields, then the secret with `before` of its bytes
    // under the default 16 KiB cap.
    let want = 16 * 1024 - before;
    let mut line = "k=v ".repeat(want / 4 + 1);
    line.truncate(want);
    line.push_str(secret);
    line.push_str(" tail");
    line
}

#[test]
fn a_secret_across_the_cap_is_masked_and_the_line_says_it_was_cut() {
    for secret in [AKID, AWS_SECRET, "Zm9vYmFyYmF6cXV4MTIzNDU2Nzg5MA=="] {
        for before in [secret.len() / 2, 8, secret.len() - 6] {
            let line = at_the_cap(secret, before);
            let out = Scrubber::new().scrub(&line);
            assert!(out.truncated_bytes > 0);
            assert!(
                out.text.ends_with(" bytes]"),
                "{}",
                &out.text[out.text.len() - 60..]
            );
            let kept = &secret[..before];
            assert!(
                !out.text.contains(&kept[..kept.len().min(8)]),
                "{secret} at {before}: {}",
                &out.text[out.text.len() - 60..]
            );
            assert!(out.text.contains("<secret>"), "{secret} at {before}");
        }
    }
}

#[test]
fn a_cut_between_tokens_masks_nothing_extra() {
    let mut s = Scrubber::with_config(ScrubConfig {
        max_bytes: 12,
        ..ScrubConfig::default()
    });
    // The cap falls on the space: the last word is whole.
    let out = s.scrub("start word  and more text after");
    assert!(out.text.starts_with("start word "), "{}", out.text);
    assert!(!out.text.contains("<secret>"), "{}", out.text);
}

#[test]
fn a_secret_at_a_small_cap_fails_closed() {
    let mut s = Scrubber::with_config(ScrubConfig {
        max_bytes: 40,
        ..ScrubConfig::default()
    });
    let out = s.scrub(&format!("login failed, token is {AKID} for svc"));
    assert!(!out.text.contains("AKIAIOSF"), "{}", out.text);
    assert!(out.text.contains("<secret>"), "{}", out.text);
    assert!(out.text.contains("[truncated"), "{}", out.text);
}

// ---------------------------------------------------------------- split lines

#[test]
fn an_aws_key_id_split_over_two_lines_goes_from_both() {
    for at in [8, 10, 12] {
        let out = clean_lines(&[
            &format!("token {}", &AKID[..at]),
            &format!("{} and more", &AKID[at..]),
        ]);
        assert!(!out[0].contains(&AKID[..8]), "{out:?}");
        assert!(
            !out[1].contains(&AKID[at..]) || AKID[at..].len() < 8,
            "{out:?}"
        );
        assert!(out[1].ends_with(" and more"), "{out:?}");
    }
}

#[test]
fn a_bare_token_split_over_two_lines_goes_from_both() {
    let (a, b) = B64.split_at(B64.len() / 2);
    let out = clean_lines(&[&format!("connecting with {a}"), &format!("{b} trailing")]);
    assert!(!out[0].contains(&a[..8]), "{out:?}");
    assert!(!out[1].contains(&b[..8]), "{out:?}");
    assert!(out[1].ends_with(" trailing"), "{out:?}");
}

#[test]
fn a_token_split_over_three_lines_goes_from_all() {
    let out = clean_lines(&["start AKIAIOSFOD", "NN7EX", "AMPLE done"]);
    assert!(!out[0].contains("AKIAIOSF"), "{out:?}");
    assert!(!out[1].contains("NN7EX"), "{out:?}");
    assert!(!out[2].contains("AMPLE"), "{out:?}");
}

#[test]
fn ordinary_lines_keep_their_first_word() {
    for (a, b) in [
        ("request failed with status", "ERROR second line"),
        ("disk is almost full", "kernel: next message"),
        (
            "rotated key id to AKIAIOSFODNN7EXAMPLE",
            "ERROR second line",
        ),
        (
            "rotated key id to AKIAIOSFODNN7EXAMPLE",
            "2026-12-17T10:00:00Z next",
        ),
        (
            "rotated key id to AKIAIOSFODNN7EXAMPLE",
            "service restarted",
        ),
        (
            "pod nginx-deployment-66b6c48dd5-4jq2n",
            "ServiceConfigurationLoader started",
        ),
    ] {
        let out = clean_lines(&[a, b]);
        assert_eq!(out[1], b, "{out:?}");
    }
}

/// `n` random-looking letters and digits, the same every run.
fn noise(n: usize) -> String {
    const ALPHA: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut x: u32 = 12345;
    (0..n)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ALPHA[(x >> 24) as usize % ALPHA.len()] as char
        })
        .collect()
}

#[test]
fn the_join_window_is_bounded() {
    // A token that never ends: every line is one long token, the window
    // (three lines, 256 bytes) holds, and every line is masked.
    let mut s = Scrubber::new();
    let line = noise(330);
    for _ in 0..10 {
        let out = s.scrub(&line);
        assert!(!out.text.contains(&line[..12]), "{}", out.text);
    }
    // Invalid UTF-8 and escapes around a break do not panic.
    let mut s = Scrubber::new();
    let _ = s.scrub_bytes(b"x \xff\xfe AKIAIOSFOD");
    let _ = s.scrub_bytes(b"\x1b[0mNN7EXAMPLE");
}

// ---------------------------------------------------------------- related fixes

#[test]
fn a_secret_key_after_a_value_that_names_it_goes() {
    // `host.example: token = x`: the colon value `token` is the next key.
    let out = clean("[    7.89] svc@host.example: token = basalt-34oldps5-meadow92!");
    assert!(!out.contains("meadow92"), "{out}");
}

#[test]
fn an_authorization_value_with_a_quoted_part_goes_whole() {
    let out = clean("Content-Type: x Authorization: \"api-key=\"basalt-6mmgsqu1-tundra18!\"");
    assert!(!out.contains("tundra18"), "{out}");
}

#[test]
fn a_long_prose_value_goes_whole() {
    let tok = format!("{}{}", B64, B64.repeat(9));
    assert!(tok.len() > 256);
    let out = clean(&format!("bad token {tok} here"));
    assert!(!out.contains(&B64[..12]), "{out}");
    assert!(out.ends_with(" here"), "{out}");
}

#[test]
fn a_private_key_in_base64_after_a_word_goes_whole() {
    // base64 of a synthetic PEM block ("-----BEGIN EC PRIVATE KEY-----", a
    // made-up body, "-----END EC PRIVATE KEY-----"), 164 characters.
    let key = "LS0tLS1CRUdJTiBFQyBQUklWQVRFIEtFWS0tLS0tClR1QzlNZWoydnNlY1dJcXNRdVNGSy9ZVC95SlgwUENiSnJYend1UDdrUkh5T0RvcW1FRkFYOEZFOFJmRVg0N0oKLS0tLS1FTkQgRUMgUFJJVkFURSBLRVktLS0tLQ==";
    let out = clean(&format!("delete session with auth token {key}."));
    assert!(
        out.starts_with("delete session with auth token <secret>"),
        "{out}"
    );
    assert!(out.len() < 60, "{out}");
}

// ---------------------------------------------------------------- over-redaction guards

#[test]
fn ordinary_line_ends_are_kept() {
    for line in [
        "retrying with backoff, trace_id: 0010f2e3d4c5b6a7",
        "CONTAINER_NAME=/webapp-7f8b3c2a",
        "snapshot created, checksums 4321fedcba987654",
        "loaded /var/lib/app/data/ServiceConfigurationLoader",
        "pod nginx-deployment-66b6c48dd5-4jq2n",
        "version 2.14.0-rc1",
        "listening on port 8080",
        "elapsed 1073741824",
        "id 123e4567-e89b-12d3-a456-426614174000",
        "image sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
    ] {
        assert_eq!(clean(line), line);
    }
}
