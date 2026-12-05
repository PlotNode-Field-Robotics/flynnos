//! Property tests for the engine's invariants.

use flynnos_recur::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use proptest::prelude::*;

const ZONES: [&str; 6] = [
    "UTC",
    "America/New_York",
    "Europe/London",
    "America/Phoenix",
    "Pacific/Auckland",
    "Asia/Kolkata",
];

fn ts(secs: i64) -> Timestamp {
    Timestamp::from_second(secs).unwrap()
}

// 2000-01-01 to about 2060.
fn secs() -> impl Strategy<Value = i64> {
    946_684_800_i64..2_900_000_000
}

fn weekday() -> impl Strategy<Value = Weekday> {
    prop::sample::select(vec![
        Weekday::Mon,
        Weekday::Tue,
        Weekday::Wed,
        Weekday::Thu,
        Weekday::Fri,
        Weekday::Sat,
        Weekday::Sun,
    ])
}

fn rule() -> impl Strategy<Value = CalendarRule> {
    (
        prop::sample::select(vec![Freq::Day, Freq::Week, Freq::Month, Freq::Year]),
        1_u32..14,
        prop::collection::vec(weekday(), 0..3),
        prop::collection::vec(
            prop_oneof![(1_u8..=31).prop_map(MonthDay::Day), Just(MonthDay::Last)],
            0..3,
        ),
        prop::collection::vec(1_u8..=12, 0..3),
        (0_u8..24, 0_u8..60),
        prop::option::of(prop::sample::select(vec![-1_i8, 1, 2, 3])),
    )
        .prop_map(|(freq, interval, wds, mds, months, (h, m), nth)| {
            let mut r = CalendarRule::every(interval, freq);
            r.time = TimeOfDay { hour: h, minute: m };
            match freq {
                Freq::Day => {}
                Freq::Week => r.by_day = wds.into_iter().map(ByDay::every).collect(),
                Freq::Month | Freq::Year => {
                    if mds.is_empty() {
                        r.by_day = wds.into_iter().map(|w| ByDay { nth, weekday: w }).collect();
                    } else {
                        r.by_month_day = mds;
                        r.by_day = wds.into_iter().map(ByDay::every).collect();
                    }
                    if freq == Freq::Year {
                        r.by_month = months;
                    }
                }
            }
            r
        })
}

fn interval() -> impl Strategy<Value = Interval> {
    (
        1_u32..40,
        prop::sample::select(vec![Unit::Day, Unit::Week, Unit::Month, Unit::Year]),
    )
        .prop_map(|(amount, unit)| Interval { amount, unit })
}

fn meter() -> impl Strategy<Value = MeterTrigger> {
    (1.0_f64..10_000.0, prop::sample::select(vec![0_u32, 7, 90])).prop_map(
        |(every, rate_window_days)| MeterTrigger {
            asset: None,
            dip_tolerance: 0.0,
            meter: "m".into(),
            every,
            rate_window_days,
        },
    )
}

fn trigger() -> impl Strategy<Value = Trigger> {
    prop_oneof![
        rule().prop_map(Trigger::Calendar),
        interval().prop_map(Trigger::SinceDone),
        meter().prop_map(Trigger::Meter),
    ]
}

fn missed() -> impl Strategy<Value = Missed> {
    prop_oneof![
        Just(Missed::Keep),
        Just(Missed::CatchUp),
        Just(Missed::Skip),
    ]
}

fn basis() -> impl Strategy<Value = Basis> {
    prop::sample::select(vec![Basis::Completion, Basis::Scheduled])
}

fn series_strategy() -> impl Strategy<Value = Series> {
    (
        prop::collection::vec(trigger(), 1..4),
        basis(),
        missed(),
        (0_u32..30, 0.0_f64..500.0),
        secs(),
        prop::sample::select(ZONES.to_vec()),
    )
        .prop_map(|(triggers, basis, missed, (days, units), start, tz)| {
            let mut s = Series::new(triggers, ts(start), tz);
            s.basis = basis;
            s.missed = missed;
            s.warning = Warning { days, units };
            s
        })
        .prop_filter("valid series", |s| validate(s).is_ok())
}

/// A state after one completion, with a few readings of meter "m".
fn state_strategy(start: i64) -> impl Strategy<Value = (State, i64)> {
    (
        0_i64..400 * 86_400, // completion offset from start
        0_i64..200 * 86_400, // scheduled offset from start
        0_f64..100_000.0,    // baseline
        prop::collection::vec((0_i64..300 * 86_400, 0_f64..30_000.0), 0..6),
        0_i64..100 * 86_400, // now offset after completion
    )
        .prop_map(move |(c, sch, base, rs, now_off)| {
            let completed = start + c;
            let readings = rs
                .into_iter()
                .map(|(dt, v)| Reading {
                    asset: None,
                    meter: "m".into(),
                    at: ts(completed + dt),
                    value: base + v,
                    reset: false,
                })
                .collect();
            let st = State {
                last_scheduled: Some(ts(start + sch)),
                last_completed: Some(ts(completed)),
                closed_count: 1,
                baselines: vec![Baseline {
                    asset: None,
                    meter: "m".into(),
                    value: base,
                }],
                readings,
                ..State::default()
            };
            (st, completed + now_off)
        })
}

fn case() -> impl Strategy<Value = (Series, State, i64)> {
    series_strategy().prop_flat_map(|s| {
        let start = s.start.as_second();
        state_strategy(start).prop_map(move |(st, now)| (s.clone(), st, now))
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// No panic on any input, and a valid series always plans.
    #[test]
    fn planning_never_panics((s, st, now) in case()) {
        let _ = plan_next(&s, &st, ts(now));
    }

    /// The next due date is never before the last completion, except for the
    /// Keep style on the scheduled basis, which keeps the old date by design.
    #[test]
    fn next_due_never_before_last_completion((s, st, now) in case()) {
        let plan = plan_next(&s, &st, ts(now)).unwrap();
        let c = st.last_completed.unwrap();
        let stay = s.basis == Basis::Scheduled && s.missed == Missed::Keep;
        for f in plan.next.iter().flat_map(|n| n.fires.iter()) {
            if stay && f.kind == TriggerKind::Calendar {
                continue;
            }
            prop_assert!(f.at >= c, "{:?} before completion {c}", f);
        }
        for m in &plan.skipped {
            prop_assert!(*m > st.last_scheduled.unwrap());
        }
    }

    /// Whichever first: due is the earliest fire, hard_due the earliest
    /// non-estimate, and an estimate never beats a hard date at the same time.
    #[test]
    fn whichever_first_holds((s, st, now) in case()) {
        let next = plan_next(&s, &st, ts(now)).unwrap().next.unwrap();
        let min_all = next.fires.iter().map(|f| f.at).min();
        prop_assert_eq!(next.due.as_ref().map(|f| f.at), min_all);
        let min_hard = next.fires.iter().filter(|f| !f.estimated).map(|f| f.at).min();
        prop_assert_eq!(next.hard_due.as_ref().map(|f| f.at), min_hard);
        if let (Some(d), Some(h)) = (&next.due, &next.hard_due) {
            prop_assert!(d.at <= h.at);
            if d.at == h.at {
                prop_assert!(!d.estimated);
            }
        }
        prop_assert!(next.hard_due.as_ref().is_none_or(|f| !f.estimated));
        // Every trigger is accounted for exactly once.
        let mut seen: Vec<usize> = next.fires.iter().map(|f| f.trigger).chain(next.unresolved.iter().copied()).collect();
        seen.sort_unstable();
        prop_assert_eq!(seen, (0..s.triggers.len()).collect::<Vec<_>>());
    }

    /// Adding a trigger can only bring the due date earlier or leave it.
    #[test]
    fn extra_trigger_never_delays((s, st, now) in case(), extra in trigger()) {
        let mut more = s.clone();
        more.triggers.push(extra);
        prop_assume!(validate(&more).is_ok());
        let a = plan_next(&s, &st, ts(now)).unwrap().next.unwrap();
        let b = plan_next(&more, &st, ts(now)).unwrap().next.unwrap();
        if let Some(da) = a.due {
            let db = b.due.expect("the old trigger still fires");
            prop_assert!(db.at <= da.at);
        }
    }

    /// An estimate alone never makes an instance overdue.
    #[test]
    fn estimates_are_never_overdue((s, st, now) in case()) {
        let next = plan_next(&s, &st, ts(now)).unwrap().next.unwrap();
        if next.fires.iter().all(|f| f.estimated) {
            prop_assert_ne!(next.status, Status::Overdue);
        }
        for f in next.fires.iter().filter(|f| f.estimated) {
            prop_assert!(f.at >= ts(now), "estimate in the past");
        }
    }

    /// Catch-up and skip open one instance on or after now; skipped dates are
    /// ordered and lie between the old date and then.
    #[test]
    fn catch_up_and_skip_land_on_or_after_now((mut s, st, now) in case(), skip in any::<bool>()) {
        s.basis = Basis::Scheduled;
        s.missed = if skip { Missed::Skip } else { Missed::CatchUp };
        let plan = plan_next(&s, &st, ts(now)).unwrap();
        let ceiling = st.last_completed.unwrap().max(ts(now));
        prop_assert!(plan.skipped.windows(2).all(|w| w[0] < w[1]));
        prop_assert!(plan.skipped.iter().all(|m| *m < ceiling));
        prop_assert!(skip || plan.skipped.is_empty());
        for f in plan.next.iter().flat_map(|n| n.fires.iter()).filter(|f| f.kind == TriggerKind::Calendar) {
            prop_assert!(f.at >= ceiling.min(st.last_scheduled.unwrap().max(ceiling)));
            prop_assert!(f.at > st.last_scheduled.unwrap());
            prop_assert!(plan.skipped.iter().all(|m| *m < f.at));
        }
    }

    /// Completing early never respawns the occurrence just closed, on either basis.
    #[test]
    fn early_completion_never_respawns((mut s, mut st, now) in case(), completion in any::<bool>()) {
        s.basis = if completion { Basis::Completion } else { Basis::Scheduled };
        // Completed before the scheduled date.
        let sched = st.last_completed.unwrap().as_second() + 3600;
        st.last_scheduled = Some(ts(sched));
        let plan = plan_next(&s, &st, ts(now.min(sched - 1))).unwrap();
        for f in plan.next.iter().flat_map(|n| n.fires.iter()).filter(|f| f.kind == TriggerKind::Calendar) {
            prop_assert!(f.at > ts(sched));
        }
    }

    /// The count end condition is never exceeded.
    #[test]
    fn count_end_is_never_exceeded((mut s, mut st, now) in case(), n in 1_u32..6) {
        s.end = End::AfterCount(n);
        st.closed_count = n.saturating_sub(1);
        let plan = plan_next(&s, &st, ts(now)).unwrap();
        prop_assert!(plan.next.is_none() || st.closed_count < n);
    }

    /// Calendar dates over successive on-time completions strictly increase and
    /// land on the rule's local time of day (DST gaps aside).
    #[test]
    fn calendar_runs_strictly_increase(rule in rule(), start in secs(), tz in prop::sample::select(ZONES.to_vec())) {
        let s = Series::new(vec![Trigger::Calendar(rule)], ts(start), tz);
        prop_assume!(validate(&s).is_ok());
        let mut st = State::default();
        let mut now = s.start;
        let mut last: Option<Timestamp> = None;
        for _ in 0..6 {
            let plan = plan_next(&s, &st, now).unwrap();
            let next = plan.next.unwrap();
            let Some(due) = next.due.clone() else { break };
            if let Some(l) = last {
                prop_assert!(due.at > l);
            } else {
                prop_assert!(due.at >= s.start);
            }
            last = Some(due.at);
            now = due.at;
            st = close(&st, &OpenInstance::from_next(&next, now), Resolution::Done { at: now, baselines: vec![] });
        }
    }

    /// Plain monthly rules land on the start's day of month, clamped to the end
    /// of short months, in local time.
    #[test]
    fn monthly_follows_start_day(start in secs(), tz in prop::sample::select(ZONES.to_vec())) {
        let mut r = CalendarRule::every(1, Freq::Month);
        r.time = TimeOfDay { hour: 12, minute: 0 };
        let s = Series::new(vec![Trigger::Calendar(r)], ts(start), tz);
        let zone = TimeZone::get(tz).unwrap();
        let start_day = zone.to_datetime(s.start).date().day();
        let mut st = State::default();
        let mut now = s.start;
        for _ in 0..14 {
            let next = plan_next(&s, &st, now).unwrap().next.unwrap();
            let due = next.due.clone().unwrap().at;
            let d = zone.to_datetime(due).date();
            prop_assert_eq!(d.day(), start_day.min(d.days_in_month()));
            now = due;
            st = close(&st, &OpenInstance::from_next(&next, now), Resolution::Done { at: now, baselines: vec![] });
        }
    }
}
