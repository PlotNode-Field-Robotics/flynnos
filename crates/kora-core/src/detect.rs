//! Detectors on plain counts and numeric series. None reads a clock: the
//! time (unix ms) or the hour of the day is always passed in.
//!
//! * [`HourlyRate`]: how often each template appears in each hour of the
//!   day, with spikes and drops ("80% CPU at 9 pm is normal, at 4 am it
//!   isn't").
//! * [`Rarity`]: a template never seen before, or rare.
//! * [`Silence`]: a template that used to appear regularly and stopped
//!   (the nightly backup that went quiet).
//! * [`fit`] and [`time_to_threshold`]: a least-squares line and when it
//!   crosses a threshold ("disk full in 3 days").
//! * [`Cusum`]: a two-sided CUSUM change-point test.
//! * [`heartbeat_overdue`]: silence from a whole Tentacle.
//!
//! A detector result becomes an [`Event`] through [`Finding::to_event`],
//! so playbooks match detector findings the same way they match log lines
//! (`source = "metrics"`, `fields = { detector = "trend", ... }`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::wire::{Event, Severity, Source};

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;

/// The hour of the day (0 to 23) of a unix-ms time at a fixed UTC offset
/// (seconds east of UTC). The caller resolves the offset for the device's
/// time zone; this crate carries no time zone data.
pub fn hour_of_day(time_ms: i64, utc_offset_s: i32) -> u8 {
    let local = time_ms.saturating_add(i64::from(utc_offset_s) * 1000);
    // rem_euclid keeps times before 1970 correct too; the result is 0..24.
    (local.rem_euclid(DAY_MS) / HOUR_MS) as u8
}

/// The minute of the day (0 to 1439), as [`hour_of_day`].
pub fn minute_of_day(time_ms: i64, utc_offset_s: i32) -> u16 {
    let local = time_ms.saturating_add(i64::from(utc_offset_s) * 1000);
    (local.rem_euclid(DAY_MS) / 60_000) as u16
}

/// An exponentially weighted mean and variance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Ewm {
    /// Samples seen.
    pub n: u32,
    /// Mean.
    pub mean: f64,
    /// Variance.
    pub var: f64,
}

impl Ewm {
    /// Add a sample with weight `alpha` (the first sample sets the mean).
    pub fn push(&mut self, x: f64, alpha: f64) {
        if !x.is_finite() {
            return;
        }
        if self.n == 0 {
            self.mean = x;
            self.var = 0.0;
        } else {
            let d = x - self.mean;
            self.mean += alpha * d;
            self.var = (1.0 - alpha) * (self.var + alpha * d * d);
        }
        self.n = self.n.saturating_add(1);
    }

    /// Standard deviation.
    pub fn std(&self) -> f64 {
        self.var.max(0.0).sqrt()
    }
}

/// The verdict on one hour's count.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RateVerdict {
    /// Not enough history for this hour yet.
    Learning,
    /// Within the usual range.
    Normal,
    /// Far more than usual.
    Spike {
        /// The usual count.
        expected: f64,
        /// Standard scores above the mean.
        z: f64,
    },
    /// Far fewer than usual.
    Drop {
        /// The usual count.
        expected: f64,
        /// Standard scores below the mean.
        z: f64,
    },
}

/// Per-template counts per hour of the day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HourlyRate {
    /// Weight of each new day.
    pub alpha: f64,
    /// Days of history needed for an hour before it judges.
    pub min_samples: u32,
    /// Standard scores that count as a spike or drop.
    pub z: f64,
    /// The smallest absolute difference that counts (so 0 to 2 is not a spike).
    pub min_delta: f64,
    /// Most templates tracked.
    pub max_templates: usize,
    stats: BTreeMap<String, Vec<Ewm>>,
}

impl Default for HourlyRate {
    fn default() -> Self {
        HourlyRate {
            alpha: 0.2,
            min_samples: 5,
            z: 3.0,
            min_delta: 5.0,
            max_templates: 20_000,
            stats: BTreeMap::new(),
        }
    }
}

impl HourlyRate {
    /// Judge a count for `template` in `hour` (0 to 23) against history,
    /// without learning it.
    pub fn check(&self, template: &str, hour: u8, count: u64) -> RateVerdict {
        let Some(e) = self
            .stats
            .get(template)
            .and_then(|v| v.get(usize::from(hour % 24)))
        else {
            return RateVerdict::Learning;
        };
        if e.n < self.min_samples {
            return RateVerdict::Learning;
        }
        let x = count as f64;
        // A floor of 1 on the spread so a perfectly steady series still
        // needs a real jump.
        let sd = e.std().max(1.0);
        let z = (x - e.mean) / sd;
        if z >= self.z && x - e.mean >= self.min_delta {
            RateVerdict::Spike {
                expected: e.mean,
                z,
            }
        } else if -z >= self.z && e.mean - x >= self.min_delta {
            RateVerdict::Drop {
                expected: e.mean,
                z: -z,
            }
        } else {
            RateVerdict::Normal
        }
    }

    /// Learn a closed hour's count for `template`.
    pub fn observe(&mut self, template: &str, hour: u8, count: u64) {
        if !self.stats.contains_key(template) && self.stats.len() >= self.max_templates {
            return;
        }
        let v = self
            .stats
            .entry(template.to_string())
            .or_insert_with(|| vec![Ewm::default(); 24]);
        if v.len() != 24 {
            v.resize(24, Ewm::default());
        }
        v[usize::from(hour % 24)].push(count as f64, self.alpha);
    }

    /// Check, then learn.
    pub fn check_and_observe(&mut self, template: &str, hour: u8, count: u64) -> RateVerdict {
        let v = self.check(template, hour, count);
        self.observe(template, hour, count);
        v
    }
}

/// How rare a template is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RarityVerdict {
    /// Never seen on this device before.
    New,
    /// Seen, but rarely.
    Rare {
        /// Times seen before this one.
        seen: u64,
    },
    /// Common.
    Common,
}

/// Template counts, for "never seen before" and "rare".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rarity {
    /// A template is rare while it has been seen at most this many times...
    pub rare_max_count: u64,
    /// ...or makes up less than this fraction of all lines.
    pub rare_fraction: f64,
    /// Most templates tracked.
    pub max_templates: usize,
    total: u64,
    counts: BTreeMap<String, u64>,
}

impl Default for Rarity {
    fn default() -> Self {
        Rarity {
            rare_max_count: 3,
            rare_fraction: 0.0001,
            max_templates: 50_000,
            total: 0,
            counts: BTreeMap::new(),
        }
    }
}

impl Rarity {
    /// Judge a template (before counting it), then count it.
    pub fn observe(&mut self, template: &str) -> RarityVerdict {
        let seen = self.counts.get(template).copied().unwrap_or(0);
        let verdict = if seen == 0 {
            RarityVerdict::New
        } else if seen <= self.rare_max_count
            || (self.total > 0 && (seen as f64) / (self.total as f64) < self.rare_fraction)
        {
            RarityVerdict::Rare { seen }
        } else {
            RarityVerdict::Common
        };
        if seen > 0 || self.counts.len() < self.max_templates {
            *self.counts.entry(template.to_string()).or_insert(0) += 1;
        }
        self.total = self.total.saturating_add(1);
        verdict
    }

    /// Times a template has been seen.
    pub fn seen(&self, template: &str) -> u64 {
        self.counts.get(template).copied().unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Seen {
    first_ms: i64,
    last_ms: i64,
    n: u64,
    mean_gap_ms: f64,
    /// The longest gap ever learned (a weekend, for a weekday job).
    #[serde(default)]
    longest_gap_ms: i64,
}

/// A scheduled job's rhythm is known after this many learned gaps...
pub const JOB_MIN_GAPS: u64 = 4;
/// ...and, for a job that runs more often than every [`JOB_SLOW_GAP_MS`],
/// after it has been watched this long, so that a weekend (or one weekly
/// pause) is part of what was learned.
pub const JOB_MIN_KNOWN_MS: i64 = 8 * DAY_MS;
/// A job with a usual gap of at least this needs no extra watching time.
pub const JOB_SLOW_GAP_MS: i64 = 2 * DAY_MS;
/// Added to every threshold: the Tentacle looks every 5 minutes, and short
/// randomised delays or a slow run must not count.
pub const JOB_MARGIN_MS: i64 = HOUR_MS;

/// A template that has gone quiet.
#[derive(Debug, Clone, PartialEq)]
pub struct Quiet {
    /// The template id.
    pub template: String,
    /// When it was last seen.
    pub last_ms: i64,
    /// Its usual gap.
    pub expected_gap_ms: i64,
    /// How long it has been quiet.
    pub quiet_ms: i64,
}

/// "It used to appear and stopped."
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Silence {
    /// Quiet for this many usual gaps counts as silent.
    pub factor: f64,
    /// It must have appeared at least this often to be expected.
    pub min_occurrences: u64,
    /// The usual gap is never taken as shorter than this (bursts).
    pub min_gap_ms: i64,
    /// Most templates tracked.
    pub max_templates: usize,
    seen: BTreeMap<String, Seen>,
}

impl Default for Silence {
    fn default() -> Self {
        Silence {
            factor: 3.0,
            min_occurrences: 5,
            min_gap_ms: 60_000,
            max_templates: 20_000,
            seen: BTreeMap::new(),
        }
    }
}

impl Silence {
    /// Record that `template` appeared at `time_ms`. Out-of-order times
    /// older than the last one are ignored.
    pub fn observe(&mut self, template: &str, time_ms: i64) {
        if let Some(s) = self.seen.get_mut(template) {
            if time_ms < s.last_ms {
                return;
            }
            let gap = time_ms.saturating_sub(s.last_ms) as f64;
            // Running mean of the gaps (n - 1 gaps so far).
            let gaps = s.n as f64;
            s.mean_gap_ms = (s.mean_gap_ms * (gaps - 1.0).max(0.0) + gap) / gaps.max(1.0);
            s.n += 1;
            s.longest_gap_ms = s.longest_gap_ms.max(time_ms.saturating_sub(s.last_ms));
            s.last_ms = time_ms;
        } else if self.seen.len() < self.max_templates {
            self.seen.insert(
                template.to_string(),
                Seen {
                    first_ms: time_ms,
                    last_ms: time_ms,
                    n: 1,
                    mean_gap_ms: 0.0,
                    longest_gap_ms: 0,
                },
            );
        }
    }

    /// The last appearance of `template`.
    pub fn last_ms(&self, template: &str) -> Option<i64> {
        self.seen.get(template).map(|s| s.last_ms)
    }

    /// Record an appearance without learning a gap from it: the time since
    /// the one before is not the job's own rhythm (the device was off, or
    /// the clock jumped). `time_ms` may be earlier than the last one.
    pub fn rebase(&mut self, template: &str, time_ms: i64) {
        match self.seen.get_mut(template) {
            Some(s) => s.last_ms = time_ms,
            None => self.observe(template, time_ms),
        }
    }

    /// Forget a template (the job was removed or disabled).
    pub fn forget(&mut self, template: &str) {
        self.seen.remove(template);
    }

    /// Is the scheduled job `template` clearly overdue at `now_ms`?
    ///
    /// Only a job whose rhythm is known ([`JOB_MIN_GAPS`] learned gaps and,
    /// for a fast job, [`JOB_MIN_KNOWN_MS`] of history) can be. The quiet
    /// time counts from the later of its last run and `awake_since_ms`, so
    /// time the device was off or asleep never makes a job late. It is
    /// overdue past the larger of 1.5 usual gaps and 1.25 times the longest
    /// gap ever learned, plus [`JOB_MARGIN_MS`]: a daily job after about
    /// 37 hours, a weekly one after about 10 and a half days.
    pub fn overdue_job(&self, template: &str, now_ms: i64, awake_since_ms: i64) -> Option<Quiet> {
        let s = self.seen.get(template)?;
        if s.n <= JOB_MIN_GAPS {
            return None;
        }
        let mean = (s.mean_gap_ms as i64).max(self.min_gap_ms);
        if mean < JOB_SLOW_GAP_MS && now_ms.saturating_sub(s.first_ms) < JOB_MIN_KNOWN_MS {
            return None;
        }
        let limit = (mean.saturating_add(mean / 2))
            .max(s.longest_gap_ms.saturating_add(s.longest_gap_ms / 4))
            .saturating_add(JOB_MARGIN_MS);
        let quiet = now_ms.saturating_sub(s.last_ms.max(awake_since_ms));
        (quiet > limit).then(|| Quiet {
            template: template.to_string(),
            last_ms: s.last_ms,
            expected_gap_ms: mean,
            quiet_ms: now_ms.saturating_sub(s.last_ms),
        })
    }

    /// Every template that is overdue at `now_ms`, oldest silence first.
    pub fn quiet(&self, now_ms: i64) -> Vec<Quiet> {
        let mut out: Vec<Quiet> = self
            .seen
            .iter()
            .filter(|(_, s)| s.n >= self.min_occurrences)
            .filter_map(|(t, s)| {
                let gap = (s.mean_gap_ms as i64).max(self.min_gap_ms);
                let quiet = now_ms.saturating_sub(s.last_ms);
                (quiet as f64 > self.factor * gap as f64).then(|| Quiet {
                    template: t.clone(),
                    last_ms: s.last_ms,
                    expected_gap_ms: gap,
                    quiet_ms: quiet,
                })
            })
            .collect();
        out.sort_by(|a, b| a.last_ms.cmp(&b.last_ms).then(a.template.cmp(&b.template)));
        out
    }
}

/// Is a heartbeat late? True when more than `misses` intervals passed
/// since the last one.
pub fn heartbeat_overdue(last_ms: i64, interval_ms: i64, misses: u32, now_ms: i64) -> bool {
    let interval = interval_ms.max(1);
    now_ms.saturating_sub(last_ms) > interval.saturating_mul(i64::from(misses.max(1)))
}

/// A least-squares line through points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinearFit {
    /// Change per second.
    pub slope_per_s: f64,
    /// The fitted value at the first point's time.
    pub intercept: f64,
    /// The first point's time, unix ms.
    pub t0_ms: i64,
    /// Goodness of fit, 0 to 1 (1 for a perfect line).
    pub r2: f64,
    /// Points used.
    pub n: usize,
}

impl LinearFit {
    /// The fitted value at `time_ms`.
    pub fn at(&self, time_ms: i64) -> f64 {
        self.intercept + self.slope_per_s * (time_ms.saturating_sub(self.t0_ms) as f64 / 1000.0)
    }
}

/// Fit a line to `(unix ms, value)` points. Needs at least 3 points that
/// are not all at one time; non-finite values are skipped.
pub fn fit(points: &[(i64, f64)]) -> Option<LinearFit> {
    let pts: Vec<(i64, f64)> = points
        .iter()
        .copied()
        .filter(|(_, y)| y.is_finite())
        .collect();
    if pts.len() < 3 {
        return None;
    }
    let t0 = pts.iter().map(|p| p.0).min()?;
    let n = pts.len() as f64;
    let xs: Vec<f64> = pts
        .iter()
        .map(|p| p.0.saturating_sub(t0) as f64 / 1000.0)
        .collect();
    let mx = xs.iter().sum::<f64>() / n;
    let my = pts.iter().map(|p| p.1).sum::<f64>() / n;
    let mut sxx = 0.0;
    let mut sxy = 0.0;
    let mut syy = 0.0;
    for (x, p) in xs.iter().zip(&pts) {
        let dx = x - mx;
        let dy = p.1 - my;
        sxx += dx * dx;
        sxy += dx * dy;
        syy += dy * dy;
    }
    if sxx <= 0.0 {
        return None;
    }
    let slope = sxy / sxx;
    let intercept = my - slope * mx;
    let r2 = if syy <= 0.0 {
        1.0
    } else {
        (sxy * sxy) / (sxx * syy)
    };
    Some(LinearFit {
        slope_per_s: slope,
        intercept,
        t0_ms: t0,
        r2,
        n: pts.len(),
    })
}

/// When a rising series reaches a threshold.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrendVerdict {
    /// Too few points, or too noisy to say.
    Unknown,
    /// Flat or falling.
    NotRising,
    /// Already at or over the threshold.
    AlreadyAbove,
    /// It will cross in `eta_ms` from now.
    Rising {
        /// Milliseconds from `now_ms` until it crosses.
        eta_ms: i64,
        /// The fit used.
        slope_per_s: f64,
    },
}

/// When will the series reach `threshold`? `min_r2` is the fit quality
/// needed to say anything (0.6 is a sensible start).
pub fn time_to_threshold(
    points: &[(i64, f64)],
    threshold: f64,
    now_ms: i64,
    min_r2: f64,
) -> TrendVerdict {
    let Some(f) = fit(points) else {
        return TrendVerdict::Unknown;
    };
    let now_val = f.at(now_ms);
    if now_val >= threshold {
        return TrendVerdict::AlreadyAbove;
    }
    if f.r2 < min_r2 {
        return TrendVerdict::Unknown;
    }
    if f.slope_per_s <= 0.0 {
        return TrendVerdict::NotRising;
    }
    let secs = (threshold - now_val) / f.slope_per_s;
    if !secs.is_finite() || secs > 1.0e12 {
        return TrendVerdict::NotRising;
    }
    TrendVerdict::Rising {
        eta_ms: (secs * 1000.0) as i64,
        slope_per_s: f.slope_per_s,
    }
}

/// Which way a series shifted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// Up.
    Up,
    /// Down.
    Down,
}

/// A detected change point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChangePoint {
    /// Which way.
    pub direction: Direction,
    /// The index of the sample that raised the alarm (0-based).
    pub index: u64,
    /// The baseline mean it shifted away from.
    pub baseline: f64,
}

/// A two-sided CUSUM test. The baseline mean and spread are learned from
/// the first `warmup` samples; `k` (slack) and `h` (alarm level) are in
/// units of that spread. The sums reset after each alarm.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cusum {
    /// Slack, in standard deviations (0.5 is usual).
    pub k: f64,
    /// Alarm level, in standard deviations (4 to 5 is usual).
    pub h: f64,
    /// Samples used to learn the baseline.
    pub warmup: u32,
    /// The spread is never taken as smaller than this.
    pub min_sigma: f64,
    n: u64,
    sum: f64,
    sum_sq: f64,
    mean: f64,
    sigma: f64,
    pos: f64,
    neg: f64,
}

impl Cusum {
    /// A new test.
    pub fn new(k: f64, h: f64, warmup: u32, min_sigma: f64) -> Cusum {
        Cusum {
            k,
            h,
            warmup: warmup.max(2),
            min_sigma: min_sigma.max(f64::MIN_POSITIVE),
            n: 0,
            sum: 0.0,
            sum_sq: 0.0,
            mean: 0.0,
            sigma: 0.0,
            pos: 0.0,
            neg: 0.0,
        }
    }

    /// The learned baseline mean (once warmed up).
    pub fn baseline(&self) -> Option<f64> {
        (self.n >= u64::from(self.warmup)).then_some(self.mean)
    }

    /// Add a sample; returns a change point when the alarm fires.
    pub fn update(&mut self, x: f64) -> Option<ChangePoint> {
        if !x.is_finite() {
            return None;
        }
        let idx = self.n;
        self.n += 1;
        let w = u64::from(self.warmup);
        if self.n <= w {
            self.sum += x;
            self.sum_sq += x * x;
            if self.n == w {
                let n = w as f64;
                self.mean = self.sum / n;
                let var = (self.sum_sq / n - self.mean * self.mean).max(0.0);
                self.sigma = var.sqrt().max(self.min_sigma);
            }
            return None;
        }
        let z = (x - self.mean) / self.sigma;
        self.pos = (self.pos + z - self.k).max(0.0);
        self.neg = (self.neg - z - self.k).max(0.0);
        let dir = if self.pos > self.h {
            Some(Direction::Up)
        } else if self.neg > self.h {
            Some(Direction::Down)
        } else {
            None
        };
        dir.map(|direction| {
            self.pos = 0.0;
            self.neg = 0.0;
            ChangePoint {
                direction,
                index: idx,
                baseline: self.mean,
            }
        })
    }
}

/// A detector result about one subject on one device.
#[derive(Debug, Clone, PartialEq)]
pub enum Finding {
    /// A template never seen before.
    NewTemplate {
        /// The template id.
        template: String,
        /// The template text.
        text: String,
    },
    /// A rate spike or drop for a template in an hour.
    Rate {
        /// The template id.
        template: String,
        /// The verdict ([`RateVerdict::Spike`] or [`RateVerdict::Drop`]).
        verdict: RateVerdict,
        /// The observed count.
        observed: u64,
    },
    /// A template went quiet.
    Silent {
        /// What went quiet.
        quiet: Quiet,
        /// The unit it belongs to, if known.
        unit: Option<String>,
    },
    /// A metric will reach a threshold.
    Trend {
        /// The metric, for example `disk_used_pct` or `mem_used_pct`.
        metric: String,
        /// What it is about, for example a mount point or a unit.
        subject: String,
        /// The threshold.
        threshold: f64,
        /// When, from now.
        eta_ms: i64,
    },
    /// A metric shifted.
    Change {
        /// The metric, for example `smart_reallocated`.
        metric: String,
        /// What it is about, for example a drive.
        subject: String,
        /// The change.
        point: ChangePoint,
    },
}

/// The fixed template of a detector event (FT-1559): what it is about, never
/// the numbers in its message, so a new ETA or percentage is the same thing
/// again. `parts` name the detector and its subject.
pub fn detector_template(parts: &[&str]) -> String {
    crate::hash::id("d-", parts)
}

fn human_ms(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    if s >= 86_400 {
        format!("{:.1}d", s as f64 / 86_400.0)
    } else if s >= 3600 {
        format!("{:.1}h", s as f64 / 3600.0)
    } else if s >= 60 {
        format!("{}m", s / 60)
    } else {
        format!("{s}s")
    }
}

impl Finding {
    /// The finding as an event (`source = metrics`, a `detector` field and
    /// the details as fields), so playbooks can match it.
    pub fn to_event(&self, device: &str, time_ms: i64) -> Event {
        match self {
            Finding::NewTemplate { template, text } => Event::new(
                device,
                Source::Metrics,
                time_ms,
                Severity::Notice,
                format!("new template {template}: {}", crate::wire::trunc(text, 512)),
            )
            .with_field("detector", "new_template")
            .with_field("template_id", template.clone())
            .with_template(detector_template(&["new_template", template])),
            Finding::Rate {
                template,
                verdict,
                observed,
            } => {
                let (kind, expected, z) = match verdict {
                    RateVerdict::Spike { expected, z } => ("spike", *expected, *z),
                    RateVerdict::Drop { expected, z } => ("drop", *expected, *z),
                    _ => ("normal", 0.0, 0.0),
                };
                Event::new(
                    device,
                    Source::Metrics,
                    time_ms,
                    Severity::Warning,
                    format!(
                        "rate {kind} for {template}: {observed} against {expected:.1} (z {z:.1})"
                    ),
                )
                .with_field("detector", "rate")
                .with_field("kind", kind)
                .with_field("template_id", template.clone())
                .with_template(detector_template(&["rate", kind, template]))
            }
            Finding::Silent { quiet, unit } => {
                let mut e = Event::new(
                    device,
                    Source::Metrics,
                    time_ms,
                    Severity::Warning,
                    format!(
                        "silence: {} quiet for {} (usually every {})",
                        quiet.template,
                        human_ms(quiet.quiet_ms),
                        human_ms(quiet.expected_gap_ms)
                    ),
                )
                .with_field("detector", "silence")
                .with_field("template_id", quiet.template.clone())
                .with_template(detector_template(&["silence", &quiet.template]));
                if let Some(u) = unit {
                    e = e.with_unit(u.clone());
                }
                e
            }
            Finding::Trend {
                metric,
                subject,
                threshold,
                eta_ms,
            } => Event::new(
                device,
                Source::Metrics,
                time_ms,
                Severity::Warning,
                format!(
                    "trend {metric} on {subject} reaches {threshold} in {}",
                    human_ms(*eta_ms)
                ),
            )
            .with_field("detector", "trend")
            .with_field("metric", metric.clone())
            .with_field("subject", subject.clone())
            .with_field("eta_s", (eta_ms / 1000).to_string())
            .with_template(detector_template(&["trend", metric, subject])),
            Finding::Change {
                metric,
                subject,
                point,
            } => {
                let dir = match point.direction {
                    Direction::Up => "up",
                    Direction::Down => "down",
                };
                Event::new(
                    device,
                    Source::Metrics,
                    time_ms,
                    Severity::Warning,
                    format!(
                        "change {metric} on {subject} shifted {dir} from {:.2}",
                        point.baseline
                    ),
                )
                .with_field("detector", "change")
                .with_field("metric", metric.clone())
                .with_field("subject", subject.clone())
                .with_field("direction", dir)
                .with_template(detector_template(&["change", metric, subject, dir]))
            }
        }
    }
}
