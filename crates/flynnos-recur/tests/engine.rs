//! Behaviour tests: calendar rules, DST, month ends, meters, missed styles,
//! end conditions, edits.

use flynnos_recur::*;
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;

fn utc(s: &str) -> Timestamp {
    s.parse().unwrap()
}

/// Local wall time in a zone, "2025-03-09T09:00".
fn local(tz: &str, s: &str) -> Timestamp {
    let dt: DateTime = s.parse().unwrap();
    TimeZone::get(tz).unwrap().to_timestamp(dt).unwrap()
}

fn series(tz: &str, start: Timestamp, triggers: Vec<Trigger>) -> Series {
    Series::new(triggers, start, tz)
}

fn mt(meter: &str, every: f64, rate_window_days: u32) -> MeterTrigger {
    MeterTrigger {
        asset: None,
        meter: meter.into(),
        every,
        dip_tolerance: 0.0,
        rate_window_days,
    }
}

fn done(at: Timestamp) -> Resolution {
    Resolution::Done {
        at,
        baselines: vec![],
    }
}

fn cal(rule: CalendarRule) -> Trigger {
    Trigger::Calendar(rule)
}

fn at(hour: u8, minute: u8) -> TimeOfDay {
    TimeOfDay { hour, minute }
}

/// First `n` calendar due dates of a series, completing each on time.
fn run(s: &Series, n: usize) -> Vec<Timestamp> {
    let mut state = State::default();
    let mut out = Vec::new();
    let mut now = s.start;
    for _ in 0..n {
        let plan = plan_next(s, &state, now).unwrap();
        let next = plan.next.unwrap();
        let due = next.due.clone().unwrap().at;
        out.push(due);
        now = due;
        let open = OpenInstance::from_next(&next, now);
        state = close(&state, &open, done(now));
    }
    out
}

fn local_strs(tz: &str, v: &[Timestamp]) -> Vec<String> {
    let tz = TimeZone::get(tz).unwrap();
    v.iter().map(|t| tz.to_datetime(*t).to_string()).collect()
}

#[test]
fn daily_every_three_days() {
    let mut r = CalendarRule::every(3, Freq::Day);
    r.time = at(8, 30);
    let s = series("UTC", utc("2025-01-01T00:00:00Z"), vec![cal(r)]);
    assert_eq!(
        local_strs("UTC", &run(&s, 3)),
        [
            "2025-01-01T08:30:00",
            "2025-01-04T08:30:00",
            "2025-01-07T08:30:00"
        ]
    );
}

#[test]
fn weekly_by_day_every_two_weeks() {
    let mut r = CalendarRule::every(2, Freq::Week);
    r.by_day = vec![ByDay::every(Weekday::Mon), ByDay::every(Weekday::Thu)];
    // 2025-01-01 is a Wednesday.
    let s = series("UTC", utc("2025-01-01T00:00:00Z"), vec![cal(r)]);
    assert_eq!(
        local_strs("UTC", &run(&s, 5)),
        [
            "2025-01-02T09:00:00",
            "2025-01-13T09:00:00",
            "2025-01-16T09:00:00",
            "2025-01-27T09:00:00",
            "2025-01-30T09:00:00",
        ]
    );
}

#[test]
fn monthly_same_day_clamps_at_month_end() {
    let r = CalendarRule::every(1, Freq::Month);
    let s = series("UTC", utc("2025-01-31T00:00:00Z"), vec![cal(r)]);
    assert_eq!(
        local_strs("UTC", &run(&s, 5)),
        [
            "2025-01-31T09:00:00",
            "2025-02-28T09:00:00",
            "2025-03-31T09:00:00",
            "2025-04-30T09:00:00",
            "2025-05-31T09:00:00",
        ]
    );
}

#[test]
fn monthly_last_day_including_leap_february() {
    let mut r = CalendarRule::every(1, Freq::Month);
    r.by_month_day = vec![MonthDay::Last];
    let s = series("UTC", utc("2024-01-15T00:00:00Z"), vec![cal(r)]);
    assert_eq!(
        local_strs("UTC", &run(&s, 3)),
        [
            "2024-01-31T09:00:00",
            "2024-02-29T09:00:00",
            "2024-03-31T09:00:00"
        ]
    );
}

#[test]
fn monthly_first_saturday_and_last_friday() {
    let mut r = CalendarRule::every(1, Freq::Month);
    r.by_day = vec![ByDay::nth(1, Weekday::Sat), ByDay::nth(-1, Weekday::Fri)];
    let s = series("UTC", utc("2025-01-01T00:00:00Z"), vec![cal(r)]);
    assert_eq!(
        local_strs("UTC", &run(&s, 4)),
        [
            "2025-01-04T09:00:00",
            "2025-01-31T09:00:00",
            "2025-02-01T09:00:00",
            "2025-02-28T09:00:00",
        ]
    );
}

#[test]
fn friday_the_thirteenth_intersects_lists() {
    let mut r = CalendarRule::every(1, Freq::Month);
    r.by_month_day = vec![MonthDay::Day(13)];
    r.by_day = vec![ByDay::every(Weekday::Fri)];
    let s = series("UTC", utc("2025-01-01T00:00:00Z"), vec![cal(r)]);
    assert_eq!(
        local_strs("UTC", &run(&s, 3)),
        [
            "2025-06-13T09:00:00",
            "2026-02-13T09:00:00",
            "2026-03-13T09:00:00"
        ]
    );
}

#[test]
fn yearly_feb_29_becomes_feb_28_in_common_years() {
    let r = CalendarRule::every(1, Freq::Year);
    let s = series("UTC", utc("2024-02-29T00:00:00Z"), vec![cal(r)]);
    assert_eq!(
        local_strs("UTC", &run(&s, 5)),
        [
            "2024-02-29T09:00:00",
            "2025-02-28T09:00:00",
            "2026-02-28T09:00:00",
            "2027-02-28T09:00:00",
            "2028-02-29T09:00:00",
        ]
    );
}

#[test]
fn every_four_years_from_feb_29_hits_only_leap_days() {
    let r = CalendarRule::every(4, Freq::Year);
    let s = series("UTC", utc("2024-02-29T00:00:00Z"), vec![cal(r)]);
    assert_eq!(
        local_strs("UTC", &run(&s, 3)),
        [
            "2024-02-29T09:00:00",
            "2028-02-29T09:00:00",
            "2032-02-29T09:00:00"
        ]
    );
}

#[test]
fn yearly_by_month_list() {
    let mut r = CalendarRule::every(1, Freq::Year);
    r.by_month = vec![3, 9];
    r.by_month_day = vec![MonthDay::Day(1)];
    let s = series("UTC", utc("2025-01-01T00:00:00Z"), vec![cal(r)]);
    assert_eq!(
        local_strs("UTC", &run(&s, 3)),
        [
            "2025-03-01T09:00:00",
            "2025-09-01T09:00:00",
            "2026-03-01T09:00:00"
        ]
    );
}

#[test]
fn dst_spring_forward_keeps_local_time() {
    // New York springs forward on 2025-03-09. A 09:00 daily rule stays at 09:00
    // local, so the gap between those two instants is 23 hours.
    let mut r = CalendarRule::every(1, Freq::Day);
    r.time = at(9, 0);
    let s = series(
        "America/New_York",
        local("America/New_York", "2025-03-08T00:00"),
        vec![cal(r)],
    );
    let v = run(&s, 3);
    assert_eq!(
        local_strs("America/New_York", &v),
        [
            "2025-03-08T09:00:00",
            "2025-03-09T09:00:00",
            "2025-03-10T09:00:00"
        ]
    );
    assert_eq!(v[1].as_second() - v[0].as_second(), 23 * 3600);
}

#[test]
fn dst_skipped_local_time_moves_forward() {
    // 02:30 does not exist on 2025-03-09 in New York; it becomes 03:30.
    let mut r = CalendarRule::every(1, Freq::Day);
    r.time = at(2, 30);
    let s = series(
        "America/New_York",
        local("America/New_York", "2025-03-08T00:00"),
        vec![cal(r)],
    );
    assert_eq!(
        local_strs("America/New_York", &run(&s, 3)),
        [
            "2025-03-08T02:30:00",
            "2025-03-09T03:30:00",
            "2025-03-10T02:30:00"
        ]
    );
}

#[test]
fn dst_fall_back_repeated_time_uses_first() {
    // 01:30 happens twice on 2025-11-02; the first (still daylight time) is used.
    let mut r = CalendarRule::every(1, Freq::Day);
    r.time = at(1, 30);
    let s = series(
        "America/New_York",
        local("America/New_York", "2025-11-01T00:00"),
        vec![cal(r)],
    );
    let v = run(&s, 3);
    assert_eq!(
        local_strs("America/New_York", &v),
        [
            "2025-11-01T01:30:00",
            "2025-11-02T01:30:00",
            "2025-11-03T01:30:00"
        ]
    );
    assert_eq!(v[1], utc("2025-11-02T05:30:00Z"));
    assert_eq!(v[2].as_second() - v[1].as_second(), 25 * 3600);
}

#[test]
fn time_zone_without_dst_is_stable() {
    let r = CalendarRule::every(1, Freq::Week);
    let s = series(
        "America/Phoenix",
        local("America/Phoenix", "2025-03-01T00:00"),
        vec![cal(r)],
    );
    let v = run(&s, 3);
    assert_eq!(v[1].as_second() - v[0].as_second(), 7 * 86_400);
}

#[test]
fn local_date_not_utc_date_decides_the_day() {
    // 19:30 UTC on Jan 1 is 08:30 on Jan 2 in Auckland (UTC+13 in January).
    let r = CalendarRule::every(1, Freq::Week);
    let s = series(
        "Pacific/Auckland",
        utc("2025-01-01T19:30:00Z"),
        vec![cal(r)],
    );
    assert_eq!(
        local_strs("Pacific/Auckland", &run(&s, 2)),
        ["2025-01-02T09:00:00", "2025-01-09T09:00:00"]
    );
}

#[test]
fn since_done_adds_months_with_clamping() {
    let s = series(
        "UTC",
        utc("2025-01-31T10:00:00Z"),
        vec![Trigger::SinceDone(Interval {
            amount: 1,
            unit: Unit::Month,
        })],
    );
    let plan = plan_next(&s, &State::default(), utc("2025-01-31T10:00:00Z")).unwrap();
    assert_eq!(
        plan.next.unwrap().due.unwrap().at,
        utc("2025-02-28T10:00:00Z")
    );
}

#[test]
fn since_done_counts_from_completion_not_schedule() {
    let mut s = series(
        "UTC",
        utc("2025-01-01T00:00:00Z"),
        vec![Trigger::SinceDone(Interval {
            amount: 6,
            unit: Unit::Month,
        })],
    );
    s.basis = Basis::Completion;
    let st = State {
        last_completed: Some(utc("2025-03-15T12:00:00Z")),
        closed_count: 1,
        ..State::default()
    };
    let next = plan_next(&s, &st, utc("2025-03-15T12:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    assert_eq!(next.due.unwrap().at, utc("2025-09-15T12:00:00Z"));
}

fn oil_series(start: Timestamp) -> Series {
    let mut s = series(
        "America/Phoenix",
        start,
        vec![
            Trigger::Meter(mt("odometer", 5000.0, 90)),
            Trigger::SinceDone(Interval {
                amount: 6,
                unit: Unit::Month,
            }),
        ],
    );
    s.basis = Basis::Completion;
    s.warning = Warning {
        days: 14,
        units: 300.0,
    };
    s
}

fn reading(at: &str, value: f64) -> Reading {
    Reading {
        asset: None,
        meter: "odometer".into(),
        at: utc(at),
        value,
        reset: false,
    }
}

fn oil_state(readings: Vec<Reading>) -> State {
    State {
        last_completed: Some(utc("2025-01-01T00:00:00Z")),
        closed_count: 1,
        baselines: vec![Baseline {
            asset: None,
            meter: "odometer".into(),
            value: 40_000.0,
        }],
        readings,
        ..State::default()
    }
}

#[test]
fn meter_projects_from_rate_and_is_estimated() {
    // 1000 miles in 30 days: 5000 miles lands 150 days after the baseline.
    let s = oil_series(utc("2025-01-01T00:00:00Z"));
    let st = oil_state(vec![reading("2025-01-31T00:00:00Z", 41_000.0)]);
    let now = utc("2025-01-31T00:00:00Z");
    let next = plan_next(&s, &st, now).unwrap().next.unwrap();
    let meter = next
        .fires
        .iter()
        .find(|f| f.kind == TriggerKind::Meter)
        .unwrap();
    assert!(meter.estimated);
    assert_eq!(meter.at, utc("2025-05-31T00:00:00Z"));
    // Six months from Jan 1 is Jul 1, later than the meter estimate: the meter
    // wins and the due date is flagged as an estimate.
    let due = next.due.unwrap();
    assert_eq!(due.kind, TriggerKind::Meter);
    assert!(due.estimated);
    // The only hard date is the since-done one, so the hard due is that one.
    assert_eq!(next.hard_due.unwrap().kind, TriggerKind::SinceDone);
    assert_eq!(next.status, Status::NotYet);
}

#[test]
fn since_done_beats_a_slow_meter() {
    let s = oil_series(utc("2025-01-01T00:00:00Z"));
    // 100 miles in 30 days: the projection is far past six months.
    let st = oil_state(vec![reading("2025-01-31T00:00:00Z", 40_100.0)]);
    let next = plan_next(&s, &st, utc("2025-01-31T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    let due = next.due.unwrap();
    assert_eq!(due.kind, TriggerKind::SinceDone);
    assert!(!due.estimated);
    assert_eq!(due.at, utc("2025-07-01T00:00:00Z"));
}

#[test]
fn meter_without_rate_is_unresolved_never_a_date() {
    let mut s = oil_series(utc("2025-01-01T00:00:00Z"));
    s.triggers.remove(1);
    let st = oil_state(vec![]);
    let next = plan_next(&s, &st, utc("2025-02-01T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    assert!(next.due.is_none());
    assert_eq!(next.unresolved, vec![0]);
}

#[test]
fn meter_without_baseline_is_unresolved() {
    let s = oil_series(utc("2025-01-01T00:00:00Z"));
    let mut st = oil_state(vec![reading("2025-01-31T00:00:00Z", 41_000.0)]);
    st.baselines.clear();
    let next = plan_next(&s, &st, utc("2025-02-01T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    assert!(next.unresolved.contains(&0));
}

#[test]
fn reached_meter_is_a_hard_overdue_date_at_the_reading_time() {
    let s = oil_series(utc("2025-01-01T00:00:00Z"));
    let st = oil_state(vec![
        reading("2025-02-01T00:00:00Z", 42_000.0),
        reading("2025-03-01T00:00:00Z", 45_100.0),
    ]);
    let next = plan_next(&s, &st, utc("2025-03-02T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    let due = next.due.unwrap();
    assert_eq!(due.kind, TriggerKind::Meter);
    assert!(!due.estimated);
    assert_eq!(due.at, utc("2025-03-01T00:00:00Z"));
    assert_eq!(next.status, Status::Overdue);
}

#[test]
fn estimate_never_makes_an_instance_overdue() {
    let s = oil_series(utc("2025-01-01T00:00:00Z"));
    // Rate says 5000 miles at about 2025-05-31, but "now" is long past it and no
    // new reading came in. The estimate is held at now and is not overdue.
    let st = oil_state(vec![reading("2025-01-31T00:00:00Z", 41_000.0)]);
    let now = utc("2025-06-15T00:00:00Z");
    let next = plan_next(&s, &st, now).unwrap().next.unwrap();
    let meter = next
        .fires
        .iter()
        .find(|f| f.kind == TriggerKind::Meter)
        .unwrap();
    assert!(meter.estimated);
    assert_eq!(meter.at, now);
    assert_eq!(next.status, Status::DueSoon);
}

#[test]
fn due_soon_by_meter_distance_and_by_days() {
    let s = oil_series(utc("2025-01-01T00:00:00Z"));
    let st = oil_state(vec![reading("2025-01-10T00:00:00Z", 44_800.0)]);
    let next = plan_next(&s, &st, utc("2025-01-10T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    assert_eq!(next.status, Status::DueSoon);
    // By days: since-done due Jul 1, warning 14 days.
    let st = oil_state(vec![]);
    let mut s2 = s.clone();
    s2.triggers.remove(0);
    let before = plan_next(&s2, &st, utc("2025-06-16T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    assert_eq!(before.status, Status::NotYet);
    let inside = plan_next(&s2, &st, utc("2025-06-18T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    assert_eq!(inside.status, Status::DueSoon);
    let past = plan_next(&s2, &st, utc("2025-07-02T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    assert_eq!(past.status, Status::Overdue);
}

#[test]
fn sparse_and_unordered_readings_use_endpoints_in_the_window() {
    let s = oil_series(utc("2025-01-01T00:00:00Z"));
    let st = oil_state(vec![
        reading("2025-03-01T00:00:00Z", 42_000.0),
        reading("2025-02-01T00:00:00Z", 41_000.0),
        reading("2025-02-01T00:00:00Z", 41_000.0),
    ]);
    // Baseline 40000 at Jan 1, 42000 at Mar 1 (59 days). Window is 90 days, so
    // all points count: 2000 in 59 days; remaining 3000 takes 88.5 days.
    let next = plan_next(&s, &st, utc("2025-03-01T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    let m = next
        .fires
        .iter()
        .find(|f| f.kind == TriggerKind::Meter)
        .unwrap();
    let expect = utc("2025-03-01T00:00:00Z").as_second()
        + (3000.0_f64 / (2000.0 / (59.0 * 86_400.0))).ceil() as i64;
    assert_eq!(m.at.as_second(), expect);
}

#[test]
fn rate_window_forgets_old_slow_driving() {
    let mut s = oil_series(utc("2025-01-01T00:00:00Z"));
    s.triggers.remove(1);
    let Trigger::Meter(m) = &mut s.triggers[0] else {
        unreachable!()
    };
    m.rate_window_days = 30;
    // Slow at first, fast lately: only the last 30 days count.
    let st = oil_state(vec![
        reading("2025-02-01T00:00:00Z", 40_100.0),
        reading("2025-05-01T00:00:00Z", 41_000.0),
        reading("2025-05-31T00:00:00Z", 42_000.0),
    ]);
    let next = plan_next(&s, &st, utc("2025-05-31T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    let f = next.due.unwrap();
    // 1000 miles per 30 days; 3000 left -> 90 days.
    assert_eq!(f.at, utc("2025-08-29T00:00:00Z"));
}

#[test]
fn readings_before_completion_and_other_meters_are_ignored() {
    let s = oil_series(utc("2025-01-01T00:00:00Z"));
    let st = oil_state(vec![
        reading("2024-06-01T00:00:00Z", 99_999.0),
        Reading {
            asset: None,
            meter: "hours".into(),
            at: utc("2025-02-01T00:00:00Z"),
            value: 1e9,
            reset: false,
        },
    ]);
    let next = plan_next(&s, &st, utc("2025-02-02T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    assert!(next.unresolved.contains(&0));
}

#[test]
fn bad_meter_values_are_errors() {
    let s = oil_series(utc("2025-01-01T00:00:00Z"));
    let st = oil_state(vec![reading("2025-02-01T00:00:00Z", f64::NAN)]);
    assert_eq!(
        plan_next(&s, &st, utc("2025-02-02T00:00:00Z")),
        Err(Error::BadMeterValue)
    );
    let mut s2 = s.clone();
    s2.triggers = vec![Trigger::Meter(mt("m", 0.0, 0))];
    assert_eq!(validate(&s2), Err(Error::BadMeterValue));
}

#[test]
fn whichever_first_across_calendar_and_since_done() {
    let r = CalendarRule::every(1, Freq::Month);
    let mut s = series(
        "UTC",
        utc("2025-01-15T00:00:00Z"),
        vec![
            cal(r),
            Trigger::SinceDone(Interval {
                amount: 10,
                unit: Unit::Day,
            }),
        ],
    );
    s.basis = Basis::Completion;
    let st = State {
        last_completed: Some(utc("2025-02-01T09:00:00Z")),
        closed_count: 1,
        ..State::default()
    };
    let next = plan_next(&s, &st, utc("2025-02-01T09:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    // Calendar: Feb 15 09:00 (from start day 15). Since-done: Feb 11 09:00.
    assert_eq!(next.due.unwrap().kind, TriggerKind::SinceDone);
    assert_eq!(next.fires.len(), 2);
}

// ---- missed styles ----

fn weekly_missed(missed: Missed) -> (Series, State) {
    // Weekly on the start weekday. The instance due 2025-01-06 09:00 UTC is
    // completed on 2025-01-27, three occurrences later.
    let mut s = series(
        "UTC",
        utc("2025-01-06T00:00:00Z"),
        vec![cal(CalendarRule::every(1, Freq::Week))],
    );
    s.missed = missed;
    let st = State {
        last_scheduled: Some(utc("2025-01-06T09:00:00Z")),
        last_completed: Some(utc("2025-01-27T12:00:00Z")),
        closed_count: 1,
        ..State::default()
    };
    (s, st)
}

#[test]
fn missed_keep_gives_one_overdue_instance() {
    let (s, st) = weekly_missed(Missed::Keep);
    let plan = plan_next(&s, &st, utc("2025-01-27T12:00:00Z")).unwrap();
    assert!(plan.skipped.is_empty());
    let next = plan.next.unwrap();
    assert_eq!(next.due.unwrap().at, utc("2025-01-13T09:00:00Z"));
    assert_eq!(next.status, Status::Overdue);
}

#[test]
fn missed_catch_up_opens_one_instance_on_or_after_now() {
    let (s, st) = weekly_missed(Missed::CatchUp);
    let plan = plan_next(&s, &st, utc("2025-01-27T12:00:00Z")).unwrap();
    assert!(plan.skipped.is_empty());
    assert_eq!(
        plan.next.unwrap().due.unwrap().at,
        utc("2025-02-03T09:00:00Z")
    );
    // An occurrence exactly at now counts ("on or after").
    let plan = plan_next(&s, &st, utc("2025-02-03T09:00:00Z")).unwrap();
    assert_eq!(
        plan.next.unwrap().due.unwrap().at,
        utc("2025-02-03T09:00:00Z")
    );
}

#[test]
fn missed_skip_records_each_skipped_occurrence() {
    let (s, st) = weekly_missed(Missed::Skip);
    let plan = plan_next(&s, &st, utc("2025-01-27T12:00:00Z")).unwrap();
    assert_eq!(
        plan.skipped,
        [
            utc("2025-01-13T09:00:00Z"),
            utc("2025-01-20T09:00:00Z"),
            utc("2025-01-27T09:00:00Z")
        ]
    );
    assert!(!plan.skipped_truncated);
    assert_eq!(
        plan.next.unwrap().due.unwrap().at,
        utc("2025-02-03T09:00:00Z")
    );
}

#[test]
fn skip_over_decades_is_capped_and_says_so() {
    let mut s = series(
        "UTC",
        utc("2000-01-01T00:00:00Z"),
        vec![cal(CalendarRule::every(1, Freq::Day))],
    );
    s.missed = Missed::Skip;
    let st = State {
        last_scheduled: Some(utc("2000-01-01T09:00:00Z")),
        last_completed: Some(utc("2025-01-01T00:00:00Z")),
        closed_count: 1,
        ..State::default()
    };
    let plan = plan_next(&s, &st, utc("2025-01-01T00:00:00Z")).unwrap();
    assert_eq!(plan.skipped.len(), 1000);
    assert!(plan.skipped_truncated);
    assert_eq!(
        plan.next.unwrap().due.unwrap().at,
        utc("2025-01-01T09:00:00Z")
    );
}

#[test]
fn completing_early_misses_nothing() {
    for missed in [Missed::Keep, Missed::CatchUp, Missed::Skip] {
        let (s, mut st) = weekly_missed(missed);
        st.last_completed = Some(utc("2025-01-02T00:00:00Z"));
        let plan = plan_next(&s, &st, utc("2025-01-02T00:00:00Z")).unwrap();
        assert!(plan.skipped.is_empty());
        assert_eq!(
            plan.next.unwrap().due.unwrap().at,
            utc("2025-01-13T09:00:00Z")
        );
    }
}

#[test]
fn completion_basis_early_does_not_respawn_the_same_occurrence() {
    // Daily at 09:00, instance due 09:00 completed at 08:00 the same day.
    let mut s = series(
        "UTC",
        utc("2025-01-01T00:00:00Z"),
        vec![cal(CalendarRule::every(1, Freq::Day))],
    );
    s.basis = Basis::Completion;
    let st = State {
        last_scheduled: Some(utc("2025-01-05T09:00:00Z")),
        last_completed: Some(utc("2025-01-05T08:00:00Z")),
        closed_count: 1,
        ..State::default()
    };
    let next = plan_next(&s, &st, utc("2025-01-05T08:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    assert_eq!(next.due.unwrap().at, utc("2025-01-06T09:00:00Z"));
    // Scheduled basis agrees.
    s.basis = Basis::Scheduled;
    let next = plan_next(&s, &st, utc("2025-01-05T08:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    assert_eq!(next.due.unwrap().at, utc("2025-01-06T09:00:00Z"));
}

#[test]
fn completion_anchor_counts_from_completion() {
    let (mut s, st) = weekly_missed(Missed::Keep);
    s.basis = Basis::Completion;
    let plan = plan_next(&s, &st, utc("2025-01-27T12:00:00Z")).unwrap();
    // Completed Mon Jan 27 at 12:00, after that day's 09:00 slot.
    assert_eq!(
        plan.next.unwrap().due.unwrap().at,
        utc("2025-02-03T09:00:00Z")
    );
}

// ---- end conditions ----

#[test]
fn end_after_count() {
    let mut s = series(
        "UTC",
        utc("2025-01-01T00:00:00Z"),
        vec![cal(CalendarRule::every(1, Freq::Day))],
    );
    s.end = End::AfterCount(2);
    let mut st = State::default();
    let p = plan_next(&s, &st, s.start).unwrap();
    assert!(p.next.is_some());
    st.closed_count = 1;
    assert!(plan_next(&s, &st, s.start).unwrap().next.is_some());
    st.closed_count = 2;
    let p = plan_next(&s, &st, s.start).unwrap();
    assert_eq!(p.ended, Some(EndReason::CountReached));
    assert!(p.next.is_none());
}

#[test]
fn end_until_date() {
    let mut s = series(
        "UTC",
        utc("2025-01-01T00:00:00Z"),
        vec![cal(CalendarRule::every(1, Freq::Day))],
    );
    s.end = End::Until(utc("2025-01-03T12:00:00Z"));
    assert_eq!(
        local_strs("UTC", &run_until(&s)),
        [
            "2025-01-01T09:00:00",
            "2025-01-02T09:00:00",
            "2025-01-03T09:00:00"
        ]
    );
}

fn run_until(s: &Series) -> Vec<Timestamp> {
    let mut state = State::default();
    let mut out = Vec::new();
    let mut now = s.start;
    for _ in 0..20 {
        let plan = plan_next(s, &state, now).unwrap();
        let Some(next) = plan.next else {
            assert_eq!(plan.ended, Some(EndReason::UntilPassed));
            break;
        };
        let due = next.due.clone().unwrap().at;
        out.push(due);
        now = due;
        state = close(&state, &OpenInstance::from_next(&next, now), done(now));
    }
    out
}

// ---- edits ----

#[test]
fn this_instance_only_keeps_the_rhythm() {
    let s = series(
        "UTC",
        utc("2025-01-06T00:00:00Z"),
        vec![cal(CalendarRule::every(1, Freq::Week))],
    );
    let st = State::default();
    let now = utc("2025-01-06T00:00:00Z");
    let next = plan_next(&s, &st, now).unwrap().next.unwrap();
    let open = OpenInstance::from_next(&next, now);
    let moved = apply_edit(
        &s,
        &st,
        &open,
        Edit::MoveDue(utc("2025-01-09T09:00:00Z")),
        Scope::ThisInstance,
        now,
    )
    .unwrap();
    assert_eq!(moved.series, s);
    assert_eq!(moved.open.override_due, Some(utc("2025-01-09T09:00:00Z")));
    assert_eq!(
        moved.open.effective_due(&next),
        Some(EffectiveDue {
            at: utc("2025-01-09T09:00:00Z"),
            estimated: false
        })
    );
    // Closing it on Jan 9: the next one is still Monday Jan 13.
    let st2 = close(&st, &moved.open, done(utc("2025-01-09T10:00:00Z")));
    let plan = plan_next(&s, &st2, utc("2025-01-09T10:00:00Z")).unwrap();
    assert_eq!(
        plan.next.unwrap().due.unwrap().at,
        utc("2025-01-13T09:00:00Z")
    );
}

#[test]
fn from_now_move_shifts_the_rhythm() {
    let s = series(
        "UTC",
        utc("2025-01-06T00:00:00Z"),
        vec![cal(CalendarRule::every(1, Freq::Week))],
    );
    let st = State::default();
    let now = utc("2025-01-06T00:00:00Z");
    let next = plan_next(&s, &st, now).unwrap().next.unwrap();
    let open = OpenInstance::from_next(&next, now);
    // Thursday Jan 9 at 09:00 from now on.
    let e = apply_edit(
        &s,
        &st,
        &open,
        Edit::MoveDue(utc("2025-01-09T00:00:00Z")),
        Scope::FromNow,
        now,
    )
    .unwrap();
    assert!(e.open.override_due.is_none());
    let st2 = close(&st, &e.open, done(utc("2025-01-09T10:00:00Z")));
    let plan = plan_next(&e.series, &st2, utc("2025-01-09T10:00:00Z")).unwrap();
    // The rule now lands on Thursday 00:00 exactly: next is Thursday Jan 16.
    assert_eq!(
        plan.next.unwrap().due.unwrap().at,
        utc("2025-01-16T00:00:00Z")
    );
}

#[test]
fn replacing_the_rule_recomputes_the_open_instance() {
    let s = series(
        "UTC",
        utc("2025-01-06T00:00:00Z"),
        vec![cal(CalendarRule::every(1, Freq::Week))],
    );
    let st = State::default();
    let now = utc("2025-01-06T00:00:00Z");
    let next = plan_next(&s, &st, now).unwrap().next.unwrap();
    let open = OpenInstance::from_next(&next, now);
    let mut new = s.clone();
    new.triggers = vec![cal(CalendarRule::every(1, Freq::Month))];
    let e = apply_edit(
        &s,
        &st,
        &open,
        Edit::ReplaceSeries(new.clone()),
        Scope::FromNow,
        now,
    )
    .unwrap();
    assert_eq!(e.series, new);
    assert_eq!(e.open.rule_due, Some(utc("2025-01-06T09:00:00Z")));
    let bad = apply_edit(
        &s,
        &st,
        &open,
        Edit::ReplaceSeries(new),
        Scope::ThisInstance,
        now,
    );
    assert!(matches!(bad, Err(Error::Unsupported(_))));
}

#[test]
fn refresh_keeps_calendar_date_but_updates_estimate_and_status() {
    let mut s = oil_series(utc("2025-01-01T00:00:00Z"));
    s.triggers.push(cal(CalendarRule::every(3, Freq::Month)));
    s.basis = Basis::Scheduled;
    s.missed = Missed::CatchUp;
    let st = oil_state(vec![reading("2025-01-31T00:00:00Z", 41_000.0)]);
    let opened = utc("2025-01-01T00:00:00Z");
    let a = refresh(&s, &st, opened, utc("2025-01-31T00:00:00Z")).unwrap();
    let b = refresh(&s, &st, opened, utc("2025-02-20T00:00:00Z")).unwrap();
    let cal_a = a
        .fires
        .iter()
        .find(|f| f.kind == TriggerKind::Calendar)
        .unwrap();
    let cal_b = b
        .fires
        .iter()
        .find(|f| f.kind == TriggerKind::Calendar)
        .unwrap();
    assert_eq!(cal_a.at, cal_b.at);
}

// ---- validation ----

#[test]
fn invalid_series_are_rejected() {
    let base = series(
        "UTC",
        utc("2025-01-01T00:00:00Z"),
        vec![cal(CalendarRule::every(1, Freq::Day))],
    );
    let mut s = base.clone();
    s.triggers.clear();
    assert_eq!(validate(&s), Err(Error::NoTriggers));
    let mut s = base.clone();
    s.tz = "Mars/Olympus".into();
    assert!(matches!(validate(&s), Err(Error::UnknownTimeZone(_))));
    let mut s = base.clone();
    s.triggers = vec![cal(CalendarRule::every(0, Freq::Day))];
    assert_eq!(validate(&s), Err(Error::ZeroInterval));
    let mut r = CalendarRule::every(1, Freq::Month);
    r.by_month_day = vec![MonthDay::Day(32)];
    let mut s = base.clone();
    s.triggers = vec![cal(r)];
    assert_eq!(validate(&s), Err(Error::BadMonthDay(32)));
    let mut r = CalendarRule::every(1, Freq::Week);
    r.by_day = vec![ByDay::nth(1, Weekday::Mon)];
    let mut s = base.clone();
    s.triggers = vec![cal(r)];
    assert!(matches!(validate(&s), Err(Error::Unsupported(_))));
    let mut r = CalendarRule::every(1, Freq::Month);
    r.by_day = vec![ByDay::nth(0, Weekday::Mon)];
    let mut s = base.clone();
    s.triggers = vec![cal(r)];
    assert_eq!(validate(&s), Err(Error::BadNth(0)));
    let mut r = CalendarRule::every(1, Freq::Day);
    r.time = at(24, 0);
    let mut s = base.clone();
    s.triggers = vec![cal(r)];
    assert_eq!(validate(&s), Err(Error::BadTime));
    let mut s = base;
    s.triggers = vec![Trigger::SinceDone(Interval {
        amount: 0,
        unit: Unit::Day,
    })];
    assert_eq!(validate(&s), Err(Error::ZeroInterval));
}

#[test]
fn rule_that_never_matches_returns_unresolved_not_a_hang() {
    // The 5th Monday of February every 100 years from 2025: no occurrence is
    // found within the search bound.
    let mut r = CalendarRule::every(100, Freq::Year);
    r.by_month = vec![2];
    r.by_day = vec![ByDay::nth(5, Weekday::Mon)];
    let s = series("UTC", utc("2025-01-01T00:00:00Z"), vec![cal(r)]);
    let next = plan_next(&s, &State::default(), s.start)
        .unwrap()
        .next
        .unwrap();
    assert!(next.due.is_none());
    assert_eq!(next.unresolved, vec![0]);
}

#[test]
fn far_future_start_and_far_past_lower_bound_are_fast() {
    let mut s = series(
        "UTC",
        utc("1971-01-01T00:00:00Z"),
        vec![cal(CalendarRule::every(1, Freq::Day))],
    );
    s.basis = Basis::Completion;
    let st = State {
        last_completed: Some(utc("2090-06-15T00:00:00Z")),
        closed_count: 1,
        ..State::default()
    };
    let next = plan_next(&s, &st, utc("2090-06-15T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    assert_eq!(next.due.unwrap().at, utc("2090-06-15T09:00:00Z"));
}

// ---- end: until uses hard dates ----

#[test]
fn until_does_not_end_a_meter_only_series_with_only_estimates() {
    let mut s = series(
        "UTC",
        utc("2025-01-01T00:00:00Z"),
        vec![Trigger::Meter(mt("odometer", 5000.0, 90))],
    );
    s.end = End::Until(utc("2025-03-01T00:00:00Z"));
    let st = oil_state(vec![reading("2025-01-10T00:00:00Z", 40_100.0)]);
    let plan = plan_next(&s, &st, utc("2025-01-10T00:00:00Z")).unwrap();
    assert_eq!(plan.ended, None);
    let next = plan.next.unwrap();
    assert!(next.due.unwrap().estimated);
    assert!(next.hard_due.is_none());
}

#[test]
fn until_ends_when_the_hard_date_and_everything_else_is_past_it() {
    let mut s = series(
        "UTC",
        utc("2025-01-01T00:00:00Z"),
        vec![Trigger::SinceDone(Interval {
            amount: 6,
            unit: Unit::Month,
        })],
    );
    s.end = End::Until(utc("2025-03-01T00:00:00Z"));
    let plan = plan_next(&s, &State::default(), s.start).unwrap();
    assert_eq!(plan.ended, Some(EndReason::UntilPassed));
}

// ---- meters: dips and resets ----

fn meter_only(tolerance: f64) -> Series {
    let mut m = mt("odometer", 5000.0, 90);
    m.dip_tolerance = tolerance;
    series("UTC", utc("2025-01-01T00:00:00Z"), vec![Trigger::Meter(m)])
}

#[test]
fn a_small_dip_is_noise_when_within_tolerance() {
    let s = meter_only(1.0);
    let st = oil_state(vec![
        reading("2025-01-11T00:00:00Z", 40_500.0),
        reading("2025-01-12T00:00:00Z", 40_499.9),
        reading("2025-01-21T00:00:00Z", 41_000.0),
    ]);
    let next = plan_next(&s, &st, utc("2025-01-21T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    // 1000 mi in 20 days: 5000 mi at 100 days.
    assert_eq!(next.due.unwrap().at, utc("2025-04-11T00:00:00Z"));
}

#[test]
fn an_unmarked_odometer_replacement_carries_the_remaining_distance() {
    let s = meter_only(1.0);
    // 40000 -> 42000, then the new odometer reads 0 and climbs 1000 in 10 days.
    // 3000 miles were left at the swap, so the new target is 3000.
    let st = oil_state(vec![
        reading("2025-02-01T00:00:00Z", 42_000.0),
        reading("2025-03-01T00:00:00Z", 0.0),
        reading("2025-03-11T00:00:00Z", 1_000.0),
    ]);
    let next = plan_next(&s, &st, utc("2025-03-11T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    let f = next.due.unwrap();
    assert!(f.estimated);
    // 100 mi/day, 2000 left: 20 days.
    assert_eq!(f.at, utc("2025-03-31T00:00:00Z"));
}

#[test]
fn a_100000_to_zero_rollover_is_a_reset() {
    let s = meter_only(1.0);
    let mut st = oil_state(vec![
        reading("2025-02-01T00:00:00Z", 99_000.0),
        reading("2025-02-11T00:00:00Z", 100_000.0),
        reading("2025-02-12T00:00:00Z", 50.0),
        reading("2025-02-22T00:00:00Z", 1_050.0),
    ]);
    st.baselines[0].value = 98_000.0;
    // Target 103000; at the swap 3000 left; new meter target 3050; 2000 left, 20 days.
    let next = plan_next(&s, &st, utc("2025-02-22T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    assert_eq!(next.due.unwrap().at, utc("2025-03-14T00:00:00Z"));
}

#[test]
fn a_marked_reset_counts_even_without_a_big_drop() {
    let s = meter_only(1.0);
    let mut r = reading("2025-02-01T00:00:00Z", 42_000.0);
    r.reset = true; // hour meter swapped for one that happens to read about the same
    let st = oil_state(vec![
        reading("2025-01-15T00:00:00Z", 42_001.0),
        r,
        reading("2025-02-11T00:00:00Z", 43_000.0),
    ]);
    let next = plan_next(&s, &st, utc("2025-02-11T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    // Remaining at swap was 40000+5000-42001 = 2999; new target 44999; 1999 left at 100/day.
    let f = next.due.unwrap();
    assert_eq!(
        f.at.as_second(),
        utc("2025-02-11T00:00:00Z").as_second()
            + (1999.0_f64 / (1000.0 / (10.0 * 86_400.0))).ceil() as i64
    );
}

#[test]
fn a_reading_crossing_the_target_after_a_reset_is_reached() {
    let s = meter_only(1.0);
    let st = oil_state(vec![
        reading("2025-02-01T00:00:00Z", 44_000.0),
        reading("2025-02-02T00:00:00Z", 0.0),
        reading("2025-03-01T00:00:00Z", 1_200.0),
    ]);
    // 1000 left at the swap; the new target is 1000, passed on Mar 1.
    let next = plan_next(&s, &st, utc("2025-03-02T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    let f = next.due.unwrap();
    assert!(!f.estimated);
    assert_eq!(f.at, utc("2025-03-01T00:00:00Z"));
}

#[test]
fn meters_are_keyed_by_asset_too() {
    let mut m = mt("odometer", 5000.0, 90);
    m.asset = Some("AS-7".into());
    let s = series("UTC", utc("2025-01-01T00:00:00Z"), vec![Trigger::Meter(m)]);
    // oil_state's baseline and readings have no asset: they do not match.
    let st = oil_state(vec![reading("2025-02-01T00:00:00Z", 42_000.0)]);
    let next = plan_next(&s, &st, utc("2025-02-02T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    assert_eq!(next.unresolved, vec![0]);
}

// ---- close resolutions ----

#[test]
fn wont_do_keeps_last_done_and_baselines_but_moves_the_schedule() {
    let s = series(
        "UTC",
        utc("2025-01-06T00:00:00Z"),
        vec![cal(CalendarRule::every(1, Freq::Week))],
    );
    let mut st = State {
        last_scheduled: Some(utc("2025-01-06T09:00:00Z")),
        last_completed: Some(utc("2025-01-05T00:00:00Z")),
        closed_count: 1,
        baselines: vec![Baseline {
            asset: None,
            meter: "odometer".into(),
            value: 1.0,
        }],
        ..State::default()
    };
    let next = plan_next(&s, &st, utc("2025-01-06T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    let open = OpenInstance::from_next(&next, utc("2025-01-06T00:00:00Z"));
    st = close(&st, &open, Resolution::WontDo);
    assert_eq!(st.last_completed, Some(utc("2025-01-05T00:00:00Z")));
    assert_eq!(st.baselines[0].value, 1.0);
    assert_eq!(st.closed_count, 2);
    assert_eq!(st.last_scheduled, open.rule_due);
    let plan = plan_next(&s, &st, utc("2025-01-14T00:00:00Z")).unwrap();
    assert_eq!(
        plan.next.unwrap().due.unwrap().at,
        utc("2025-01-20T09:00:00Z")
    );
}

#[test]
fn done_moves_last_done_and_baselines() {
    let st = State::default();
    let open = OpenInstance {
        opened_at: utc("2025-01-01T00:00:00Z"),
        rule_due: Some(utc("2025-01-02T09:00:00Z")),
        override_due: None,
    };
    let b = vec![Baseline {
        asset: None,
        meter: "odometer".into(),
        value: 7.0,
    }];
    let st = close(
        &st,
        &open,
        Resolution::Done {
            at: utc("2025-01-03T00:00:00Z"),
            baselines: b.clone(),
        },
    );
    assert_eq!(st.last_completed, Some(utc("2025-01-03T00:00:00Z")));
    assert_eq!(st.baselines, b);
}

#[test]
fn effective_due_never_hands_back_an_estimate_as_a_plain_date() {
    let mut s = oil_series(utc("2025-01-01T00:00:00Z"));
    s.basis = Basis::Completion;
    let st = oil_state(vec![reading("2025-01-31T00:00:00Z", 41_000.0)]);
    let now = utc("2025-01-31T00:00:00Z");
    let next = plan_next(&s, &st, now).unwrap().next.unwrap();
    let open = OpenInstance::from_next(&next, now);
    // The estimate (May 31) is earlier than the hard since-done date (Jul 1);
    // the hard date is what comes back, unflagged.
    let e = open.effective_due(&next).unwrap();
    assert_eq!(
        e,
        EffectiveDue {
            at: utc("2025-07-01T00:00:00Z"),
            estimated: false
        }
    );
    // Meter only: the estimate comes back flagged.
    s.triggers.remove(1);
    let next = plan_next(&s, &st, now).unwrap().next.unwrap();
    let e = open.effective_due(&next).unwrap();
    assert!(e.estimated);
    // A hand-set override is a plain date.
    let moved = apply_edit(
        &s,
        &st,
        &open,
        Edit::MoveDue(utc("2025-02-02T00:00:00Z")),
        Scope::ThisInstance,
        now,
    )
    .unwrap();
    assert_eq!(
        moved.open.effective_due(&next),
        Some(EffectiveDue {
            at: utc("2025-02-02T00:00:00Z"),
            estimated: false
        })
    );
}

// ---- move from now on ----

#[test]
fn from_now_move_lands_exactly_and_keeps_since_done_and_readings() {
    let now = utc("2025-01-06T00:00:00Z");
    let mut s = oil_series(utc("2025-01-01T00:00:00Z"));
    s.basis = Basis::Scheduled;
    s.triggers.push(cal(CalendarRule::every(1, Freq::Week)));
    // No completion yet: since-done counts from the series start, readings from it.
    let st = State {
        baselines: vec![Baseline {
            asset: None,
            meter: "odometer".into(),
            value: 40_000.0,
        }],
        readings: vec![reading("2025-01-05T00:00:00Z", 40_500.0)],
        ..State::default()
    };
    let next = plan_next(&s, &st, now).unwrap().next.unwrap();
    let open = OpenInstance::from_next(&next, now);
    let target = utc("2025-01-09T15:30:00Z"); // a Thursday
    let e = apply_edit(&s, &st, &open, Edit::MoveDue(target), Scope::FromNow, now).unwrap();
    assert_eq!(e.open.rule_due, Some(target));
    assert_eq!(e.series.start, s.start);
    assert_eq!(e.series.triggers[0], s.triggers[0]);
    assert_eq!(e.series.triggers[1], s.triggers[1]);
    // The rule itself now produces exactly that instant for the open copy.
    let again = refresh(&e.series, &st, open.opened_at, now).unwrap();
    let cal_fire = again
        .fires
        .iter()
        .find(|f| f.kind == TriggerKind::Calendar)
        .unwrap();
    assert_eq!(cal_fire.at, target);
    // The since-done date and the meter estimate are unchanged by the edit.
    let before = next
        .fires
        .iter()
        .filter(|f| f.kind != TriggerKind::Calendar)
        .cloned()
        .collect::<Vec<_>>();
    let after = again
        .fires
        .iter()
        .filter(|f| f.kind != TriggerKind::Calendar)
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(before, after);
    assert!(before.iter().any(|f| f.kind == TriggerKind::Meter));
    // And the rhythm continues weekly from there.
    let st2 = close(
        &st,
        &e.open,
        Resolution::Done {
            at: utc("2025-01-09T16:00:00Z"),
            baselines: st.baselines.clone(),
        },
    );
    let plan = plan_next(&e.series, &st2, utc("2025-01-09T16:00:00Z")).unwrap();
    let cal_next = plan
        .next
        .unwrap()
        .fires
        .into_iter()
        .find(|f| f.kind == TriggerKind::Calendar)
        .unwrap();
    assert_eq!(cal_next.at, utc("2025-01-16T15:30:00Z"));
}

#[test]
fn from_now_move_adjusts_monthly_and_yearly_rules() {
    let now = utc("2025-01-06T00:00:00Z");
    for (freq, target, next_due) in [
        (Freq::Month, "2025-02-17T08:00:00Z", "2025-03-17T08:00:00Z"),
        (Freq::Year, "2025-02-17T08:00:00Z", "2026-02-17T08:00:00Z"),
    ] {
        let s = series(
            "UTC",
            utc("2025-01-01T00:00:00Z"),
            vec![cal(CalendarRule::every(1, freq))],
        );
        let st = State::default();
        let next = plan_next(&s, &st, now).unwrap().next.unwrap();
        let open = OpenInstance::from_next(&next, now);
        let e = apply_edit(
            &s,
            &st,
            &open,
            Edit::MoveDue(utc(target)),
            Scope::FromNow,
            now,
        )
        .unwrap();
        assert_eq!(e.open.rule_due, Some(utc(target)));
        let st2 = close(&st, &e.open, done(utc(target)));
        let plan = plan_next(&e.series, &st2, utc(target)).unwrap();
        assert_eq!(plan.next.unwrap().due.unwrap().at, utc(next_due));
    }
}

#[test]
fn from_now_move_without_a_calendar_trigger_sets_an_override_and_invents_no_rule_due() {
    let now = utc("2025-01-06T00:00:00Z");
    let s = series(
        "UTC",
        utc("2025-01-01T00:00:00Z"),
        vec![Trigger::SinceDone(Interval {
            amount: 3,
            unit: Unit::Month,
        })],
    );
    let st = State::default();
    let next = plan_next(&s, &st, now).unwrap().next.unwrap();
    let open = OpenInstance::from_next(&next, now);
    assert_eq!(open.rule_due, None);
    let t = utc("2025-02-02T10:00:00Z");
    let e = apply_edit(&s, &st, &open, Edit::MoveDue(t), Scope::FromNow, now).unwrap();
    assert_eq!(e.series, s);
    assert_eq!(e.open.rule_due, None);
    assert_eq!(e.open.override_due, Some(t));
}

// ---- validation nits ----

#[test]
fn days_that_never_occur_are_rejected() {
    let mut r = CalendarRule::every(1, Freq::Year);
    r.by_month = vec![2];
    r.by_month_day = vec![MonthDay::Day(30)];
    let s = series("UTC", utc("2025-01-01T00:00:00Z"), vec![cal(r.clone())]);
    assert!(matches!(validate(&s), Err(Error::Unsupported(_))));
    r.by_month = vec![2, 3];
    let s = series("UTC", utc("2025-01-01T00:00:00Z"), vec![cal(r)]);
    assert_eq!(validate(&s), Ok(()));
}

#[test]
fn explicit_31st_skips_short_months_instead_of_clamping() {
    let mut r = CalendarRule::every(1, Freq::Month);
    r.by_month_day = vec![MonthDay::Day(31)];
    let s = series("UTC", utc("2025-01-01T00:00:00Z"), vec![cal(r)]);
    assert_eq!(
        local_strs("UTC", &run(&s, 4)),
        [
            "2025-01-31T09:00:00",
            "2025-03-31T09:00:00",
            "2025-05-31T09:00:00",
            "2025-07-31T09:00:00"
        ]
    );
}

#[test]
fn friday_the_31st_only_on_real_31sts() {
    let mut r = CalendarRule::every(1, Freq::Month);
    r.by_month_day = vec![MonthDay::Day(31)];
    r.by_day = vec![ByDay::every(Weekday::Fri)];
    let s = series("UTC", utc("2025-01-01T00:00:00Z"), vec![cal(r)]);
    assert_eq!(
        local_strs("UTC", &run(&s, 2)),
        ["2025-01-31T09:00:00", "2025-10-31T09:00:00"]
    );
}

#[test]
fn warning_window_counts_calendar_days_across_dst() {
    // New York springs forward on 2025-03-09. Due 2025-03-10 09:00 local, warn 2
    // days: the window opens at 2025-03-08 09:00 local, not 08:00 or 10:00.
    let tz = "America/New_York";
    let mut s = series(
        tz,
        local(tz, "2025-03-10T00:00"),
        vec![cal(CalendarRule::every(1, Freq::Week))],
    );
    s.warning.days = 2;
    let st = State::default();
    let before = plan_next(&s, &st, local(tz, "2025-03-08T08:59"))
        .unwrap()
        .next
        .unwrap();
    assert_eq!(before.status, Status::NotYet);
    let at = plan_next(&s, &st, local(tz, "2025-03-08T09:00"))
        .unwrap()
        .next
        .unwrap();
    assert_eq!(at.status, Status::DueSoon);
}
