//! Must-redact tests for the scrubber leaks the Forge scrub-redteam found
//! (FT-1324, FT-1325, FT-1330, FT-1337) and tests that kill the Forge mutant
//! survivors FT-1331 to FT-1334 (rounds r202612210617-9883929 to
//! r202612210730-ab71d3a). FT-1335 (`needs_decode` always true: `decode_run`
//! returns `None` for a run it did not change, so the extra pass is a no-op)
//! is an equivalent mutant; FT-1336 is killed by a unit test next to
//! `parse_ipv4` in `scrub.rs`. All secrets are synthetic.

use kora_core::scrub::Scrubber;

fn one(line: &str) -> String {
    Scrubber::new().clean(line)
}

/// FT-1337, `bearer_token+plain+kv_other`: a random token after a few words
/// and a colon (`secret found in: X`), where the general judge reads the
/// token as an identifier by chance (a few word-like runs in 35 characters).
#[test]
fn a_token_after_secret_found_in_goes() {
    let tok = "mZvFBZuzyCOOBTIrf5WuhvwiqhfzagJc4gk";
    assert_eq!(
        one(&format!(
            "Failed to validate API token on host api.example.com, secret found in: {tok}"
        )),
        "Failed to validate API token on host api.example.com, secret found in: <secret>"
    );
    assert_eq!(
        one(&format!("token leaked in: {tok}")),
        "token leaked in: <secret>"
    );
    assert_eq!(
        one(&format!("the password was stored here = {tok} ok")),
        "the password was stored here = <secret> ok"
    );
}

/// Near misses of the rule above: words and a colon after the cue, but the
/// value is not a random token.
#[test]
fn prose_after_a_cue_word_and_a_colon_stays() {
    for line in [
        // An identifier, not a random token.
        "secret found in: ExampleServiceConfigurationLoader2026 ok",
        // (`secret found in: Ab3Xk9QzPm4Rt7 ok`, a letter-and-digit value of
        // up to 19 characters, was kept here before FT-1338: after a cue and
        // a few words it now goes, see `scrub_forge_leaks_r6.rs`.)
        // One case only.
        "secret found in: abcdefghijklmnopqrstuvwxyz ok",
        // A path.
        "secret found in: /etc/example/service/config.yaml ok",
        // No separator after the words.
        "token expired for session mZvFBZuzyCOOBTIrf5Wuhvwiq ok",
        // More than three words between the cue and the colon.
        "secret that was found by the scanner in: ExampleServiceConfigurationLoader2026Handler ok",
    ] {
        assert_eq!(one(line), line, "{line:?}");
    }
}

/// Bearer values in the key forms and the header form: the whole value goes,
/// the scheme word and the separator stay.
#[test]
fn bearer_values_go_in_every_form() {
    assert_eq!(
        one("Authorization: Bearer hunter2hunter2"),
        "Authorization: Bearer <secret>"
    );
    assert_eq!(
        one("sent Bearer hunter2hunter2 now"),
        "sent Bearer <secret> now"
    );
    assert_eq!(one("bearer=hunter2hunter2"), "bearer=<secret>");
    assert_eq!(one("bearer: hunter2hunter2"), "bearer: <secret>");
    assert_eq!(one("bearer = hunter2hunter2"), "bearer = <secret>");
    assert_eq!(one("BEARER=hunter2hunter2 tail"), "BEARER=<secret> tail");
    assert_eq!(one("bearer=\"hunter2hunter2\""), "bearer=\"<secret>\"");
    assert_eq!(one("bearer='hunter2hunter2'"), "bearer='<secret>'");
    assert_eq!(one("x-bearer=hunter2hunter2"), "x-bearer=<secret>");
}

/// Basic values: the header form, the key forms and `user:pass` in a URL.
#[test]
fn basic_values_go_in_every_form() {
    assert_eq!(
        one("Authorization: Basic aGVsbG86d29ybGQ0"),
        "Authorization: Basic <secret>"
    );
    assert_eq!(one("basic=aGVsbG86d29ybGQ0"), "basic=<secret>");
    assert_eq!(one("basic: aGVsbG86d29ybGQ0"), "basic: <secret>");
    assert_eq!(one("basic = aGVsbG86d29ybGQ0 x"), "basic = <secret> x");
    for line in [
        "GET https://alice:hunter2pw@host.example.com/path",
        "GET https://alice:SyntheticPassword@host.example.com/path",
        "connect to ftp://svc:OnlyLettersHere@files.example.com now",
    ] {
        let out = one(line);
        assert!(
            !out.contains("hunter2pw")
                && !out.contains("SyntheticPassword")
                && !out.contains("OnlyLettersHere"),
            "{line:?} -> {out:?}"
        );
    }
}

/// Near misses for bearer and basic: prose and short or plain values stay.
#[test]
fn bearer_and_basic_in_prose_stay() {
    for line in [
        "bearer of bad news",
        "The bearer of bad news arrived",
        "basic setup complete",
        "Basic setup: done",
        "bearer=true",
        "bearer: none",
        "basic=false",
        "basic: yes",
        "using bearer_auth mode",
        "the bearer, a man",
    ] {
        assert_eq!(one(line), line, "{line:?}");
    }
}

/// FT-1330, `basic_auth+plain+kv_other`: base64 of `user:password` where the
/// password has both cases and no digit, behind a key that is no secret name.
#[test]
fn a_basic_credential_with_no_digit_in_the_password_goes() {
    assert_eq!(
        one(
            "worker svc-backup host=backup.example.com data=Zm9yZ2V3dmFyOkVEamFZa3VSZWZyZVlscFo= retry=3"
        ),
        "worker svc-backup host=backup.example.com data=<secret> retry=3"
    );
    // Low entropy, so only the decoded pair can give it away: `aaaaa:aaaAAAAaa`.
    assert_eq!(
        one("value=YWFhYWE6YWFhQUFBQWFh next"),
        "value=<secret> next"
    );
}

/// Near misses for the rule above: a pair whose password is one case, or
/// has no letter, is not a credential.
#[test]
fn base64_of_a_plain_pair_stays() {
    // `aaaaa:aaaaaaaaa` and `aaaaa:AAAAAAAAA`: one case.
    assert_eq!(
        one("value=YWFhYWE6YWFhYWFhYWFh ok"),
        "value=YWFhYWE6YWFhYWFhYWFh ok"
    );
    assert_eq!(
        one("value=YWFhYWE6QUFBQUFBQUFB ok"),
        "value=YWFhYWE6QUFBQUFBQUFB ok"
    );
}

/// FT-1324 and FT-1325: a secret key whose value is itself a secret key
/// (`credentials: access_key: X`) hid only the inner key and left its value.
#[test]
fn a_secret_key_holding_a_secret_key_takes_its_value() {
    let line = "Starting backup with credentials: access_key: basalt-7hvhmxp6-orchid93!, secret_key: plover-nqy5o4ff-juniper20!";
    assert_eq!(
        one(line),
        "Starting backup with credentials: <secret>, secret_key: <secret>"
    );
    // After a long run of fields (the pad_long shape of FT-1324).
    let pad = (0..120)
        .map(|i| format!("f{i}=none{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let out = one(&format!("{pad} {line}"));
    assert!(!out.contains("basalt-7hvhmxp6") && !out.contains("plover-nqy5o4ff"));
    assert!(
        out.ends_with("credentials: <secret>, secret_key: <secret>"),
        "{out}"
    );
    // The `=` form, and a tab between.
    assert_eq!(
        one("credentials: api_key=\tbasalt-7hvhmxp6-orchid93! tail"),
        "credentials: <secret> tail"
    );
    assert_eq!(
        one("secret: token: hunter2hunter2 tail"),
        "secret: <secret> tail"
    );
}

/// Near misses for the nested key: an inner name that is no secret name takes
/// nothing, and nothing after the inner key is nothing to take.
#[test]
fn a_secret_key_holding_a_plain_key_does_not_take_what_follows() {
    assert_eq!(one("token: hostname: web01"), "token: <secret> web01");
    assert_eq!(one("credentials: access_key:"), "credentials: <secret>");
    assert_eq!(one("credentials: access_key:  "), "credentials: <secret>  ");
}

/// `base64_decode`, `% 4 == 1` (FT-1331, `%` to `/`): a token of 21
/// characters is not whole base64 (one character is left over), so it is not
/// decoded; with the leftover cut it would decode to the same text as the 20
/// character token before it. The text is `aaaaa:aaaaaa111`, whose base64 has
/// too little entropy to be cut on its own.
#[test]
fn base64_with_a_leftover_character_is_not_decoded() {
    assert_eq!(one("data=YWFhYWE6YWFhYWFhMTEx"), "data=<secret>");
    assert_eq!(
        one("data=YWFhYWE6YWFhYWFhMTExA ok"),
        "data=YWFhYWE6YWFhYWFhMTExA ok"
    );
    assert_eq!(
        one("data=YWFhYWE6YWFhYWFhMTExa ok"),
        "data=YWFhYWE6YWFhYWFhMTExa ok"
    );
}

/// `env_key_value` (FT-1332, `||` to `&&` in `upper || lower`; FT-1334, `&&`
/// to `||` in `contains('/') && path_like`): a value of one letter case and
/// digits behind an upper-case `...KEY` name goes, and so does one with a
/// slash that is not a path.
#[test]
fn an_env_key_with_one_case_or_a_slash_goes() {
    assert_eq!(
        one("SIGNING_KEY=q8w3z7k2m9x4c6v1b5"),
        "SIGNING_KEY=<secret>"
    );
    assert_eq!(
        one("SIGNING_KEY=Q8W3Z7K2M9X4C6V1B5"),
        "SIGNING_KEY=<secret>"
    );
    assert_eq!(one("SIGNING_KEY=Ab3Xk9/QzPm4Rt7Wy"), "SIGNING_KEY=<secret>");
}

/// `env_key_value`, the entropy bound (FT-1333, `-` to `/` in
/// `log2(len) - 0.9`): a value of 17 characters needs 3.2 bits per character,
/// not 4.0; this one has 3.97.
#[test]
fn an_env_key_value_of_a_little_under_four_bits_goes() {
    assert_eq!(one("SIGNING_KEY=Kq7Zp2Xw9Lm4Vb8Nq"), "SIGNING_KEY=<secret>");
}

/// Near misses for `env_key_value`: short values, plain words, a path.
#[test]
fn plain_env_key_values_stay() {
    for line in [
        "PRIMARY_KEY=id",
        "SORT_KEY=name",
        "SIGNING_KEY=Ab3Xk9QzPm ok",
        "SIGNING_KEY=/var/lib/example/keys ok",
        "SIGNING_KEY=ExampleServiceConfigurationLoader ok",
    ] {
        assert_eq!(one(line), line, "{line:?}");
    }
}

/// A worded cue that fails the token test must not hide a second cue inside
/// its words (review of PR 853): the scan looks again from the end of the
/// first cue word.
#[test]
fn a_second_cue_inside_the_words_still_works() {
    assert_eq!(
        one("password for api key: Zq8xK2mP9wLd"),
        "password for api key: <secret>"
    );
    assert_eq!(
        one("secret api key: Zq8xK2mP9wLd"),
        "secret api key: <secret>"
    );
    // The inner cue is the third word before the colon.
    assert_eq!(
        one("password is api key: Zq8xK2mP9wLd"),
        "password is api key: <secret>"
    );
    assert_eq!(
        one("secret was the api_key: Zq8xK2mP9wLd ok"),
        "secret was the api_key: <secret> ok"
    );
}

/// The whole bearer or basic value goes, whatever characters it holds.
#[test]
fn a_bearer_value_with_symbols_goes_whole() {
    assert_eq!(one("bearer=abc!defghijk"), "bearer=<secret>");
    assert_eq!(
        one("bearer=abc!def@ghi#jk$l%m tail"),
        "bearer=<secret> tail"
    );
    assert_eq!(one("Bearer ab(cd)efgh!ij, next"), "Bearer <secret>, next");
    assert_eq!(one("basic: ab*cd^efgh~ij;next"), "basic: <secret>;next");
    assert_eq!(one("bearer=abc!defghijk&x=1"), "bearer=<secret>&x=1");
}

/// JSON forms, a tab after the scheme and a tab after the header colon.
#[test]
fn bearer_and_basic_in_json_and_with_tabs_go() {
    assert_eq!(
        one("{\"bearer\": \"hunter2hunter2\"}"),
        "{\"bearer\": \"<secret>\"}"
    );
    assert_eq!(
        one("{\"bearer\":\"hunter2hunter2\",\"a\":1}"),
        "{\"bearer\":\"<secret>\",\"a\":1}"
    );
    assert_eq!(
        one("{\"authorization\": \"Bearer hunter2hunter2\"}"),
        "{\"authorization\": \"Bearer <secret>\"}"
    );
    assert_eq!(
        one("sent Bearer\thunter2hunter2 now"),
        "sent Bearer\t<secret> now"
    );
    assert_eq!(
        one("Authorization:\tBasic aGVsbG86d29ybGQ0"),
        "Authorization:\tBasic <secret>"
    );
    assert_eq!(
        one("Authorization:\tBearer hunter2hunter2"),
        "Authorization:\tBearer <secret>"
    );
}

/// White space between the word and its value never crosses a line.
#[test]
fn bearer_and_basic_do_not_reach_over_a_line_end() {
    for line in ["bearer:\nDocumentation", "basic =\nconfiguration"] {
        assert_eq!(one(line), line, "{line:?}");
    }
}

/// A line break after the word is still white space: the value on the next
/// line goes (it did on main, `\s+`).
#[test]
fn a_bearer_value_on_the_next_line_goes() {
    assert_eq!(one("Bearer\nhunter2hunter2"), "Bearer\n<secret>");
    assert_eq!(one("basic\n aGVsbG86d29ybGQ0"), "basic\n <secret>");
    for line in ["Bearer\r\nhunter2hunter2", "bearer\r hunter2hunter2"] {
        let out = one(line);
        assert!(
            out.contains("<secret>") && !out.contains("hunter2hunter2"),
            "{line:?} -> {out:?}"
        );
    }
}

/// The `contexts` family of `kill_scrub_edges.rs` moved for 64 inputs of one
/// shape when the bearer value widened (PR 853, checked by printing every
/// output on main and on the branch in CI and comparing them): a header
/// behind a letter (`é`), so that the header rule does not fire (`\b`), and a
/// token with the same letter glued behind it. The letter used to stay
/// behind the placeholder; it is now part of the value. The kind count is
/// the same. These are the inputs, with their outputs on both sides.
#[test]
fn a_letter_glued_to_a_bearer_value_goes_with_it() {
    for (line, want) in [
        (
            "\u{e9}Authorization: Bearer JTRGL9SD\u{e9} end",
            "\u{e9}Authorization: Bearer <secret> end",
        ),
        (
            "\u{e9}Authorization: Bearer 3yV9S+SVFpcvvJfr2lE+\u{e9} end",
            "\u{e9}Authorization: Bearer <secret> end",
        ),
        (
            "\u{e9}Authorization: Bearer -f6s0cwk8Rgz4q7n\u{e9} end",
            "\u{e9}Authorization: Bearer <secret> end",
        ),
        (
            "\u{e9}Authorization: Bearer GA7FP2G33LYBM7KTLHDS\u{e9} end",
            "\u{e9}Authorization: Bearer <secret> end",
        ),
        (
            "\u{e9}Authorization: Bearer 9IErdZbRCh1kxiXEZzUUeWifv__sIer7npybzXK\u{e9} end",
            "\u{e9}Authorization: Bearer <secret> end",
        ),
    ] {
        let r = Scrubber::new().scrub(line);
        assert_eq!(r.text, want, "{line:?}");
        assert_eq!(r.redactions.counts.get("auth_header"), Some(&1), "{line:?}");
        assert_eq!(r.redactions.counts.len(), 1, "{line:?}");
    }
}
