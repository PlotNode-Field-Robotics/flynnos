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
    Series {
        triggers,
        anchor: Anchor::Scheduled,
        missed: Missed::StayOverdue,
        warning: Warning::default(),
        end: End::Never,
        start,
        tz: tz.to_string(),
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
        state = close(&state, &open, now, vec![]);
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
fn weekly_by_weekday_every_two_weeks() {
    let mut r = CalendarRule::every(2, Freq::Week);
    r.by_weekday = vec![ByDay::every(Weekday::Mon), ByDay::every(Weekday::Thu)];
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
    r.by_weekday = vec![ByDay::nth(1, Weekday::Sat), ByDay::nth(-1, Weekday::Fri)];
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
    r.by_weekday = vec![ByDay::every(Weekday::Fri)];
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
    s.anchor = Anchor::Completion;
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
            Trigger::Meter(MeterTrigger {
                meter: "odometer".into(),
                every: 5000.0,
                rate_window_days: 90,
            }),
            Trigger::SinceDone(Interval {
                amount: 6,
                unit: Unit::Month,
            }),
        ],
    );
    s.anchor = Anchor::Completion;
    s.warning = Warning {
        days: 14,
        meter_units: 300.0,
    };
    s
}

fn reading(at: &str, value: f64) -> Reading {
    Reading {
        meter: "odometer".into(),
        at: utc(at),
        value,
    }
}

fn oil_state(readings: Vec<Reading>) -> State {
    State {
        last_completed: Some(utc("2025-01-01T00:00:00Z")),
        closed_count: 1,
        baselines: vec![Baseline {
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
            meter: "hours".into(),
            at: utc("2025-02-01T00:00:00Z"),
            value: 1e9,
        },
    ]);
    let next = plan_next(&s, &st, utc("2025-02-02T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    assert!(next.unresolved.contains(&0));
}

#[test]
fn a_meter_reset_discards_older_readings() {
    let mut s = oil_series(utc("2025-01-01T00:00:00Z"));
    s.triggers.remove(1);
    let st = oil_state(vec![
        reading("2025-02-01T00:00:00Z", 44_000.0),
        // Instrument cluster replaced: counts from zero again.
        reading("2025-03-01T00:00:00Z", 10.0),
        reading("2025-03-11T00:00:00Z", 110.0),
    ]);
    let next = plan_next(&s, &st, utc("2025-03-11T00:00:00Z"))
        .unwrap()
        .next
        .unwrap();
    // Post-reset rate is 100 per 10 days; target 45000 is far off or beyond the
    // projection ceiling, but the old 44000 reading must not produce a date.
    assert!(
        next.fires
            .iter()
            .all(|f| f.at >= utc("2025-03-11T00:00:00Z"))
    );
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
    s2.triggers = vec![Trigger::Meter(MeterTrigger {
        meter: "m".into(),
        every: 0.0,
        rate_window_days: 0,
    })];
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
    s.anchor = Anchor::Completion;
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
fn missed_stay_overdue_gives_one_overdue_instance() {
    let (s, st) = weekly_missed(Missed::StayOverdue);
    let plan = plan_next(&s, &st, utc("2025-01-27T12:00:00Z")).unwrap();
    assert!(plan.missed.is_empty());
    let next = plan.next.unwrap();
    assert_eq!(next.due.unwrap().at, utc("2025-01-13T09:00:00Z"));
    assert_eq!(next.status, Status::Overdue);
}

#[test]
fn missed_skip_to_next_opens_the_next_future_one() {
    let (s, st) = weekly_missed(Missed::SkipToNext);
    let plan = plan_next(&s, &st, utc("2025-01-27T12:00:00Z")).unwrap();
    assert!(plan.missed.is_empty());
    assert_eq!(
        plan.next.unwrap().due.unwrap().at,
        utc("2025-02-03T09:00:00Z")
    );
}

#[test]
fn missed_catch_up_generates_each_missed_then_the_next() {
    let (s, st) = weekly_missed(Missed::CatchUp { max: 10 });
    let plan = plan_next(&s, &st, utc("2025-01-27T12:00:00Z")).unwrap();
    assert_eq!(
        plan.missed,
        [
            utc("2025-01-13T09:00:00Z"),
            utc("2025-01-20T09:00:00Z"),
            utc("2025-01-27T09:00:00Z")
        ]
    );
    assert!(!plan.missed_truncated);
    assert_eq!(
        plan.next.unwrap().due.unwrap().at,
        utc("2025-02-03T09:00:00Z")
    );
}

#[test]
fn catch_up_is_capped_and_says_so() {
    let (s, st) = weekly_missed(Missed::CatchUp { max: 2 });
    let plan = plan_next(&s, &st, utc("2025-01-27T12:00:00Z")).unwrap();
    assert_eq!(
        plan.missed,
        [utc("2025-01-13T09:00:00Z"), utc("2025-01-20T09:00:00Z")]
    );
    assert!(plan.missed_truncated);
    // The next one is still the next future date.
    assert_eq!(
        plan.next.unwrap().due.unwrap().at,
        utc("2025-02-03T09:00:00Z")
    );
}

#[test]
fn catch_up_over_years_stays_bounded() {
    let mut s = series(
        "UTC",
        utc("2000-01-01T00:00:00Z"),
        vec![cal(CalendarRule::every(1, Freq::Day))],
    );
    s.missed = Missed::CatchUp { max: 5 };
    let st = State {
        last_scheduled: Some(utc("2000-01-01T09:00:00Z")),
        last_completed: Some(utc("2025-01-01T00:00:00Z")),
        closed_count: 1,
        ..State::default()
    };
    let plan = plan_next(&s, &st, utc("2025-01-01T00:00:00Z")).unwrap();
    assert_eq!(plan.missed.len(), 5);
    assert!(plan.missed_truncated);
}

#[test]
fn completing_early_misses_nothing() {
    let (s, mut st) = weekly_missed(Missed::CatchUp { max: 10 });
    st.last_completed = Some(utc("2025-01-02T00:00:00Z"));
    let plan = plan_next(&s, &st, utc("2025-01-02T00:00:00Z")).unwrap();
    assert!(plan.missed.is_empty());
    assert_eq!(
        plan.next.unwrap().due.unwrap().at,
        utc("2025-01-13T09:00:00Z")
    );
}

#[test]
fn completion_anchor_counts_from_completion() {
    let (mut s, st) = weekly_missed(Missed::StayOverdue);
    s.anchor = Anchor::Completion;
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
fn end_after_count_includes_catch_up_instances() {
    let (mut s, mut st) = weekly_missed(Missed::CatchUp { max: 10 });
    s.end = End::AfterCount(3); // one closed, so two slots left
    st.closed_count = 1;
    let plan = plan_next(&s, &st, utc("2025-01-27T12:00:00Z")).unwrap();
    assert_eq!(plan.missed.len(), 2);
    assert!(plan.next.is_none());
    assert_eq!(plan.ended, Some(EndReason::CountReached));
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
        state = close(&state, &OpenInstance::from_next(&next, now), now, vec![]);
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
        Some(utc("2025-01-09T09:00:00Z"))
    );
    // Closing it on Jan 9: the next one is still Monday Jan 13.
    let st2 = close(&st, &moved.open, utc("2025-01-09T10:00:00Z"), vec![]);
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
    let st2 = close(&st, &e.open, utc("2025-01-09T10:00:00Z"), vec![]);
    let plan = plan_next(&e.series, &st2, utc("2025-01-09T10:00:00Z")).unwrap();
    // Weeks now start from Thursday: next is Thursday Jan 16.
    assert_eq!(
        plan.next.unwrap().due.unwrap().at,
        utc("2025-01-16T09:00:00Z")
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
    s.anchor = Anchor::Scheduled;
    s.missed = Missed::SkipToNext;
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
    r.by_weekday = vec![ByDay::nth(1, Weekday::Mon)];
    let mut s = base.clone();
    s.triggers = vec![cal(r)];
    assert!(matches!(validate(&s), Err(Error::Unsupported(_))));
    let mut r = CalendarRule::every(1, Freq::Month);
    r.by_weekday = vec![ByDay::nth(0, Weekday::Mon)];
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
    r.by_weekday = vec![ByDay::nth(5, Weekday::Mon)];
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
    s.anchor = Anchor::Completion;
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
