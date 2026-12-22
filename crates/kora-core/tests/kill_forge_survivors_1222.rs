//! Tests for the Forge survivors of 22 December (FT-1404, FT-1408, FT-1409,
//! FT-1410, FT-1411, FT-1412, FT-1413, FT-1423, FT-1424, FT-1425): the unit
//! test of `changes_units`, the one-hour cover of `superseded_by`, what
//! `resolved` forgets, the fingerprint of `with_field`, and four scrubber
//! helpers (`remember`, `prose_value`, `device_name`) reached through the
//! public scrubber. Synthetic data only.

use kora_core::Planner;
use kora_core::planner::{PlanContext, SuppressReason};
use kora_core::playbook;
use kora_core::scrub::Scrubber;
use kora_core::wire::{Event, Severity, Source};

const T0: i64 = 1_797_000_000_000;
const MIN: i64 = 60_000;
const HOUR: i64 = 3_600_000;

fn ctx(now_ms: i64) -> PlanContext {
    PlanContext {
        now_ms,
        ..PlanContext::default()
    }
}

// ---------------------------------------------------------------- planner

/// A timer job that failed on its own error: only a playbook that changes
/// a unit is held to one try (FT-1356).
fn timer_event() -> Event {
    Event::new(
        "DV-1",
        Source::App,
        T0,
        Severity::Error,
        "nightly.service: Failed with result 'exit-code'.",
    )
    .with_field("timer_job", "yes")
}

/// Plan the timer event twice, a cooldown apart, for one playbook `x` with
/// three tries; say whether the second plan is the escalation.
fn second_plan_escalates(pause: &str, remedy: &str) -> bool {
    let text = format!(
        "[playbook.x]\nmatch = {{ source = \"app\" }}\nseverity = \"low\"\nexplain = \"e\"\npause = [{pause}]\nremedy = [{remedy}]\nmax_tries = 3\ncooldown = \"1m\"\n"
    );
    let mut p = Planner::new(playbook::parse(&text).expect("parses"), Vec::new());
    let e = timer_event();
    let first = p.plan(&e, &ctx(T0));
    assert_eq!(first.plans.len(), 1, "{pause} {remedy}: first plan");
    assert!(
        !first.plans[0].escalated,
        "{pause} {remedy}: first escalates"
    );
    let second = p.plan(&e, &ctx(T0 + 2 * MIN));
    assert_eq!(second.plans.len(), 1, "{pause} {remedy}: second plan");
    second.plans[0].escalated
}

/// FT-1404, FT-1408, FT-1425, `changes_units`: a unit verb, or a pause of a
/// unit, makes the playbook one that changes units; nothing else does.
#[test]
fn only_a_playbook_that_changes_a_unit_is_held_to_one_try_for_a_timer_job() {
    // A unit verb in the remedy.
    assert!(second_plan_escalates("", "\"restart_unit:sonarr.service\""));
    // A pause of a unit, with a remedy that changes none.
    assert!(second_plan_escalates(
        "\"unit:sonarr.service\"",
        "\"record:note\""
    ));
    // No unit anywhere: it keeps its three tries.
    assert!(!second_plan_escalates("", "\"record:note\""));
    // A pause that is not of a unit is not a unit change.
    assert!(!second_plan_escalates("\"docker:web\"", "\"record:note\""));
    assert!(!second_plan_escalates(
        "\"torrents:web\"",
        "\"record:note\""
    ));
    // A step that is not a pause, whose first word is `unit`, is none either.
    assert!(!second_plan_escalates("", "\"record:unit\""));
}

fn cover_planner() -> Planner {
    let text = "\
[playbook.cover]
match = { source = \"app\" }
severity = \"low\"
explain = \"e\"
remedy = [\"record:c\"]
supersedes = [\"covered\"]

[playbook.covered]
match = { source = \"journal\" }
severity = \"low\"
explain = \"e\"
remedy = [\"record:d\"]
";
    Planner::new(playbook::parse(text).expect("parses"), Vec::new())
}

fn covered_event(device: &str) -> Event {
    Event::new(device, Source::Journal, T0, Severity::Error, "boom").with_unit("u.service")
}

/// Is the `covered` playbook held back by `cover` for this device's unit at
/// this time? (A copy of the planner, so a plan made here changes nothing.)
fn held_back(p: &Planner, device: &str, now_ms: i64) -> bool {
    let out = p.clone().plan(&covered_event(device), &ctx(now_ms));
    let held = out
        .suppressed
        .iter()
        .any(|s| matches!(&s.reason, SuppressReason::Superseded { by } if by == "cover"));
    assert_eq!(held, out.plans.is_empty(), "{out:?}");
    held
}

/// FT-1424, `superseded_by`: the cover starts the moment it is made, and
/// lasts less than an hour, not an hour and not before it was made.
#[test]
fn a_cover_lasts_from_the_moment_it_is_made_to_just_under_an_hour() {
    let mut p = cover_planner();
    p.confirmed("cover", "DV-1", "k", "u.service", T0);
    assert!(held_back(&p, "DV-1", T0), "the same millisecond");
    assert!(held_back(&p, "DV-1", T0 + 30 * MIN));
    assert!(
        held_back(&p, "DV-1", T0 + HOUR - 1),
        "one ms short of an hour"
    );
    assert!(!held_back(&p, "DV-1", T0 + HOUR), "an hour is over");
    assert!(!held_back(&p, "DV-1", T0 + HOUR + 1));
    assert!(!held_back(&p, "DV-1", T0 - 1), "a clock set back");
    // Another unit, another device: not covered.
    let out = p.clone().plan(
        &Event::new("DV-1", Source::Journal, T0, Severity::Error, "boom").with_unit("v.service"),
        &ctx(T0),
    );
    assert_eq!(out.plans.len(), 1);
    assert!(!held_back(&p, "DV-2", T0));
}

/// FT-1423, `resolved`: it forgets the cover of that device and that key,
/// and no other (another key on the device, the same key on another device).
#[test]
fn resolving_forgets_only_the_cover_of_that_device_and_key() {
    let mut p = cover_planner();
    p.confirmed("cover", "DV-1", "k1", "u.service", T0);
    p.confirmed("cover", "DV-1", "k2", "u.service", T0);
    p.confirmed("cover", "DV-2", "k1", "u.service", T0);
    assert!(held_back(&p, "DV-1", T0));
    assert!(held_back(&p, "DV-2", T0));
    p.resolved("cover", "DV-1", "k1");
    // DV-1 is still covered by its other key, DV-2 by its own.
    assert!(held_back(&p, "DV-1", T0), "DV-1 k2 stays");
    assert!(held_back(&p, "DV-2", T0), "DV-2 k1 stays");
    p.resolved("cover", "DV-1", "k2");
    assert!(!held_back(&p, "DV-1", T0), "both DV-1 covers are gone");
    assert!(held_back(&p, "DV-2", T0), "DV-2 k1 stays");
    p.resolved("cover", "DV-2", "k1");
    assert!(!held_back(&p, "DV-2", T0));
    // Another playbook's cover for the same device and key stays.
    let mut p = cover_planner();
    p.confirmed("cover", "DV-1", "k1", "u.service", T0);
    p.resolved("other", "DV-1", "k1");
    assert!(held_back(&p, "DV-1", T0), "a different playbook resolved");
}

// ------------------------------------------------------------------- wire

fn base_event() -> Event {
    Event::new("DV-1", Source::Journal, 0, Severity::Info, "x").with_unit("a.service")
}

/// FT-1413, `with_field`: a field named `unit_scope` refreshes the
/// fingerprint, any other field leaves it alone.
#[test]
fn only_the_unit_scope_field_refreshes_the_fingerprint() {
    let mut want = base_event();
    want.fields.insert("unit_scope".into(), "user".into());
    want.refresh_fingerprint();
    assert_ne!(want.fingerprint, base_event().fingerprint);

    // A stale fingerprint is made right by `unit_scope`...
    let mut e = base_event();
    e.fingerprint = "stale".into();
    let e = e.with_field("unit_scope", "user");
    assert_eq!(e.fingerprint, want.fingerprint);

    // ...and left as it was by any other field.
    let mut e = base_event();
    e.fingerprint = "stale".into();
    let e = e.with_field("pid", "42").with_field("unit_scopes", "user");
    assert_eq!(e.fingerprint, "stale");
}

/// FT-1412, `refresh_fingerprint`: a user manager's unit has its own
/// fingerprint; the system scope, and no or an empty scope, have none.
#[test]
fn a_user_scope_is_part_of_the_fingerprint_and_the_system_scope_is_not() {
    let plain = base_event().fingerprint;
    let with = |scope: &str| base_event().with_field("unit_scope", scope).fingerprint;
    assert_eq!(with("system"), plain);
    assert_eq!(with(""), plain);
    assert_ne!(with("user"), plain);
    assert_ne!(with("user"), with("other"));
}

// ------------------------------------------------------------------ scrub

fn one(line: &str) -> String {
    Scrubber::new().clean(line)
}

/// FT-1409, `device_name`: only a device id (2 or 3 capitals, a hyphen, 1 to
/// 4 digits), or after a cue other than `password` a role and a number, is
/// no secret after `secret found in:`. Every near miss goes.
#[test]
fn only_a_real_device_name_stays_after_a_cue_in_prose() {
    // Stay: a device id after any cue, a host after a cue that is not a password.
    for line in [
        "secret found in: DV-13",
        "password found in: DV-13",
        "secret found in: web01",
        "secret found in: WEB01",
    ] {
        assert_eq!(one(line), line, "{line}");
    }
    // Go, after `secret`: one capital, lower case, 5 digits, a role with 4
    // digits, a role with a letter among its digits, a word that is no role.
    for value in ["D-13", "dv-13", "DV-12345", "web1234", "web1x", "xyz01"] {
        assert_eq!(
            one(&format!("secret found in: {value}")),
            "secret found in: <secret>",
            "{value}"
        );
    }
    // Go, after `password`: a host name is a common password.
    assert_eq!(
        one("password found in: web01"),
        "password found in: <secret>"
    );
}

/// FT-1410, `prose_value`: a value with `://` is an address, not a password,
/// even when it has letters and a digit. (`https:` would be read as the
/// separator and `//...` as the value, so the scheme has a `+`.)
#[test]
fn a_web_address_after_a_password_cue_stays() {
    let line = "the password git+ssh://example.test/reset2026 was sent";
    assert_eq!(one(line), line);
    // A word with letters and a digit in the same place goes.
    assert_eq!(
        one("the password hunter2024 was sent"),
        "the password <secret> was sent"
    );
}

/// FT-1411, `remember`: at most 64 values are remembered on one line. The
/// second look at the line cuts a repeat of the 64th removed value, and
/// leaves one of the 65th.
#[test]
fn a_line_remembers_64_removed_values_and_no_more() {
    let value = |i: usize| format!("Sunrise-Harbor-Meadow{i:03}");
    let line = |n: usize| {
        let pairs: Vec<String> = (1..=n).map(|i| format!("password={}", value(i))).collect();
        format!("{} again {}", pairs.join(" "), value(n))
    };
    let out = one(&line(64));
    assert!(!out.contains(&value(64)), "64 values remembered: {out}");
    assert_eq!(out.matches("<secret>").count(), 65, "{out}");
    let out = one(&line(65));
    assert!(out.contains(&value(65)), "the 65th is not remembered");
    assert_eq!(out.matches(&value(65)).count(), 1, "{out}");
}
