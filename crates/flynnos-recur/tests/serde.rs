//! The stored format is frozen to docs/design/tickets-spec.md section 7:
//! round trips, golden JSON, forward compatibility.
#![cfg(feature = "serde")]

use flynnos_recur::*;
use serde_json::{Value, json};

fn utc(s: &str) -> jiff::Timestamp {
    s.parse().unwrap()
}

fn sample() -> Series {
    let mut rule = CalendarRule::every(1, Freq::Month);
    rule.by_day = vec![ByDay::nth(1, Weekday::Sat), ByDay::nth(-1, Weekday::Fri)];
    let mut by_md = CalendarRule::every(2, Freq::Year);
    by_md.by_month = vec![3];
    by_md.by_month_day = vec![MonthDay::Day(1), MonthDay::Last];
    by_md.dtstart = Some(utc("2025-03-01T00:00:00Z"));
    let mut s = Series::new(
        vec![
            Trigger::Calendar(rule),
            Trigger::Calendar(by_md),
            Trigger::SinceDone(Interval {
                amount: 6,
                unit: Unit::Month,
            }),
            Trigger::Meter(MeterTrigger {
                asset: Some("AS-7".into()),
                meter: "odometer".into(),
                every: 5000.0,
                dip_tolerance: 2.5,
                rate_window_days: 60,
            }),
        ],
        utc("2025-01-01T00:00:00Z"),
        "America/Phoenix",
    );
    s.anchor = Anchor::Planned;
    s.basis = Basis::Completion;
    s.missed = Missed::Skip;
    s.warning = Warning {
        days: 14,
        units: 300.0,
    };
    s.end = End::Until(utc("2030-01-01T00:00:00Z"));
    s
}

#[test]
fn series_round_trips() {
    let s = sample();
    let text = serde_json::to_string(&s).unwrap();
    let back: Series = serde_json::from_str(&text).unwrap();
    assert_eq!(back, s);
    for end in [
        End::Never,
        End::AfterCount(12),
        End::Until(utc("2031-02-03T04:05:06Z")),
    ] {
        let mut s = sample();
        s.end = end;
        let back: Series = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }
}

#[test]
fn triggers_use_the_spec_shapes() {
    let v: Value = serde_json::to_value(sample()).unwrap();
    let t = &v["triggers"];
    assert_eq!(
        t[0],
        json!({"calendar": {"freq": "monthly", "interval": 1, "by_day": ["1SA", "-1FR"],
                            "by_month_day": [], "by_month": [], "time": "09:00"}})
    );
    assert_eq!(t[1]["calendar"]["by_month_day"], json!([1, -1]),);
    assert_eq!(t[1]["calendar"]["dtstart"], json!("2025-03-01T00:00:00Z"));
    assert_eq!(t[2], json!({"since_done": "P6M"}));
    assert_eq!(
        t[3],
        json!({"meter": {"asset": "AS-7", "meter": "odometer", "every": 5000.0,
                         "dip_tolerance": 2.5, "rate_window_days": 60}})
    );
    assert_eq!(v["v"], json!(1));
    assert_eq!(v["anchor"], json!("planned"));
    assert_eq!(v["basis"], json!("completion"));
    assert_eq!(v["missed"], json!("skip"));
    assert_eq!(v["warn"], json!({"days": 14, "units": 300.0}));
    assert_eq!(v["end"], json!({"until": "2030-01-01T00:00:00Z"}));
}

#[test]
fn spec_documents_load_with_defaults() {
    // The spec's own examples, with everything optional left out.
    let doc = json!({
        "triggers": [
            {"calendar": {"freq": "weekly", "by_day": ["SA"]}},
            {"since_done": "P6M"},
            {"meter": {"asset": "AS-7", "meter": "odometer", "every": 5000}}
        ],
        "start": "2025-01-01T00:00:00Z",
        "tz": "America/Phoenix"
    });
    let s: Series = serde_json::from_value(doc).unwrap();
    assert_eq!(s.v, SCHEMA_VERSION);
    assert_eq!(s.anchor, Anchor::Due);
    assert_eq!(s.missed, Missed::Keep);
    assert_eq!(s.basis, Basis::Scheduled);
    assert_eq!(s.end, End::Never);
    let Trigger::Calendar(c) = &s.triggers[0] else {
        panic!()
    };
    assert_eq!(c.interval, 1);
    assert_eq!(c.by_day, vec![ByDay::every(Weekday::Sat)]);
    let Trigger::Meter(m) = &s.triggers[2] else {
        panic!()
    };
    assert_eq!(m.rate_window_days, 90);
    assert_eq!(m.dip_tolerance, 0.0);
    validate(&s).unwrap();
}

#[test]
fn unknown_fields_are_ignored_and_newer_versions_refused() {
    let mut v = serde_json::to_value(sample()).unwrap();
    v["something_from_the_future"] = json!({"x": 1});
    let s: Series = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(s, sample());
    v["v"] = json!(2);
    let s: Series = serde_json::from_value(v).unwrap();
    assert_eq!(validate(&s), Err(Error::UnknownVersion(2)));
}

#[test]
fn bad_strings_are_rejected() {
    for bad in [
        json!({"since_done": "6 months"}),
        json!({"since_done": "PT6H"}),
        json!({"since_done": "P"}),
        json!({"calendar": {"freq": "weekly", "by_day": ["XX"]}}),
        json!({"calendar": {"freq": "monthly", "by_month_day": [0]}}),
        json!({"calendar": {"freq": "monthly", "by_month_day": [32]}}),
        json!({"calendar": {"freq": "daily", "time": "25:00"}}),
        json!({"calendar": {"freq": "fortnightly"}}),
    ] {
        assert!(
            serde_json::from_value::<Trigger>(bad.clone()).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn state_plan_and_open_instance_round_trip() {
    let s = sample();
    let now = utc("2025-02-01T00:00:00Z");
    let st = State {
        last_scheduled: Some(utc("2025-01-04T09:00:00Z")),
        last_completed: Some(utc("2025-01-05T00:00:00Z")),
        closed_count: 3,
        baselines: vec![Baseline {
            asset: Some("AS-7".into()),
            meter: "odometer".into(),
            value: 100.0,
        }],
        readings: vec![
            Reading {
                asset: Some("AS-7".into()),
                meter: "odometer".into(),
                at: utc("2025-01-20T00:00:00Z"),
                value: 400.0,
                reset: false,
            },
            Reading {
                asset: Some("AS-7".into()),
                meter: "odometer".into(),
                at: utc("2025-01-21T00:00:00Z"),
                value: 0.0,
                reset: true,
            },
        ],
        ..State::default()
    };
    let back: State = serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
    assert_eq!(back, st);
    let plan = plan_next(&s, &st, now).unwrap();
    let back: Plan = serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
    assert_eq!(back, plan);
    let open = OpenInstance::from_next(plan.next.as_ref().unwrap(), now);
    let back: OpenInstance = serde_json::from_str(&serde_json::to_string(&open).unwrap()).unwrap();
    assert_eq!(back, open);
    // A state saved by an older writer, with nothing but the dates, still loads.
    let old: State =
        serde_json::from_value(json!({"last_completed": "2025-01-05T00:00:00Z"})).unwrap();
    assert_eq!(old.closed_count, 0);
    assert_eq!(old.v, SCHEMA_VERSION);
}

#[test]
fn weekday_codes_are_the_two_letter_rrule_ones() {
    for (w, code) in [
        (Weekday::Mon, "MO"),
        (Weekday::Tue, "TU"),
        (Weekday::Wed, "WE"),
        (Weekday::Thu, "TH"),
        (Weekday::Fri, "FR"),
        (Weekday::Sat, "SA"),
        (Weekday::Sun, "SU"),
    ] {
        assert_eq!(serde_json::to_value(ByDay::every(w)).unwrap(), json!(code));
        assert_eq!(serde_json::to_value(w).unwrap(), json!(code));
    }
}
