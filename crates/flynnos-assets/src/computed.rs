//! What an asset's reads work out from its readings (tickets-spec §5.1,
//! §5.2): never stored, the same on every replay.
//!
//! - `meters`: the latest reading of each meter, skipping corrected ones;
//! - `location`: where it is, by the location rule;
//! - `log`: the items `about` it, newest first.
//!
//! Readings are ordered by `at` (or, without one, by when they were
//! recorded), then by number. A bare date is the start of that day in the
//! home time zone (F-013, through an [`OffsetFn`]); a date-time carries its
//! own offset.

use crate::kinds::{ASSET, LOCATION_METER, READING_PREFIX};
use flynnos_items::ids::{display, make_id};
use flynnos_items::model::{ItemState, View};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

/// The home zone's UTC offset in seconds at an instant (ms since 1970 UTC).
/// The service builds it from its home zone setting (F-013).
pub type OffsetFn = Arc<dyn Fn(i64) -> i32 + Send + Sync>;

/// UTC: the default when no home zone is set.
pub fn utc() -> OffsetFn {
    Arc::new(|_| 0)
}

/// The names of the computed fields of an asset and of a reading.
pub const NAMES: &[&str] = &["meters", "location", "log", "corrected_by"];

/// A non-manual reading moves the location at once from this confidence.
pub const LOCATION_MIN_CONFIDENCE: f64 = 0.8;
/// Or when this many disagreeing readings in a row name one place ...
pub const LOCATION_STREAK: usize = 3;
/// ... within this window.
pub const LOCATION_WINDOW_MS: i64 = 30 * 60_000;
/// How many items `log` lists.
pub const LOG_MAX: usize = 10;

const DAY_MS: i64 = 86_400_000;

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// A `When` (already checked by the store) as ms since 1970 UTC; a bare
/// date is the start of that day in the zone `off` gives.
pub fn when_ms_in(s: &str, off: &OffsetFn) -> Option<i64> {
    if s.len() == 10 {
        let utc = when_ms(s)?;
        return Some(utc - i64::from(off(utc)) * 1000);
    }
    when_ms(s)
}

/// A `When` (already checked by the store) as ms since 1970 UTC; a bare
/// date is the start of that day in UTC.
pub fn when_ms(s: &str) -> Option<i64> {
    let date = |d: &str| -> Option<i64> {
        let b = d.as_bytes();
        if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
            return None;
        }
        Some(days_from_civil(
            d.get(0..4)?.parse().ok()?,
            d.get(5..7)?.parse().ok()?,
            d.get(8..10)?.parse().ok()?,
        ))
    };
    if s.len() == 10 {
        return date(s).map(|d| d * DAY_MS);
    }
    let (d, rest) = s.split_once('T')?;
    let day = date(d)?;
    let rest = rest.split('[').next()?;
    let (time, off_min) = if let Some(t) = rest.strip_suffix('Z') {
        (t, 0i64)
    } else {
        let i = rest.rfind(['+', '-'])?;
        let (t, o) = (&rest[..i], &rest[i..]);
        let sign = if o.starts_with('-') { -1 } else { 1 };
        let (h, m) = o[1..].split_once(':')?;
        (
            t,
            sign * (h.parse::<i64>().ok()? * 60 + m.parse::<i64>().ok()?),
        )
    };
    let time = time.split('.').next()?;
    let mut parts = time.split(':');
    let h: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let sec: i64 = parts.next().map_or(Some(0), |x| x.parse().ok())?;
    Some(day * DAY_MS + ((h * 60 + m) * 60 + sec) * 1000 - off_min * 60_000)
}

/// An instant as a UTC `When` (`"2026-12-06T17:00:00Z"`).
pub fn when_text(ms: i64) -> String {
    let (y, m, d) = civil_from_days(ms.div_euclid(DAY_MS));
    let s = ms.rem_euclid(DAY_MS) / 1000;
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        s / 3600,
        s / 60 % 60,
        s % 60
    )
}

/// An instant in the home zone (`"2026-12-06T10:00:00-07:00"`), like the
/// `t_local` the rest of FlynnOS shows (FT-961).
pub fn local_text(ms: i64, off: &OffsetFn) -> String {
    let o = off(ms);
    if o == 0 {
        return when_text(ms);
    }
    let w = when_text(ms + i64::from(o) * 1000);
    let a = o.unsigned_abs() / 60;
    format!(
        "{}{}{:02}:{:02}",
        w.trim_end_matches('Z'),
        if o < 0 { '-' } else { '+' },
        a / 60,
        a % 60
    )
}

/// A reading's time for display: its `at` in the home zone (a bare date
/// stays a date), else when it was recorded.
pub fn reading_when(r: &ItemState, off: &OffsetFn) -> String {
    match text(r, "at") {
        Some(a) if a.len() == 10 => a.to_owned(),
        Some(a) => when_ms_in(a, off).map_or_else(|| a.to_owned(), |ms| local_text(ms, off)),
        None => local_text(r.created.t, off),
    }
}

pub fn text<'a>(it: &'a ItemState, f: &str) -> Option<&'a str> {
    it.fields.get(f).and_then(Value::as_str)
}

/// `"AS-7"` as an item id of `prefix`.
pub fn ref_id(s: &str, prefix: &str) -> Option<u64> {
    let (p, n) = s.split_once('-')?;
    if p != prefix || n.starts_with('0') {
        return None;
    }
    make_id(prefix, n.parse().ok()?)
}

/// When a reading was taken: its `at`, else when it was recorded.
pub fn reading_at(r: &ItemState, off: &OffsetFn) -> i64 {
    text(r, "at")
        .and_then(|a| when_ms_in(a, off))
        .unwrap_or(r.created.t)
}

/// Every reading in the view that is not voided, in id order.
pub fn readings(view: &View) -> impl Iterator<Item = &ItemState> {
    let lo = make_id(READING_PREFIX, 1).unwrap_or(u64::MAX);
    let hi = make_id(READING_PREFIX, flynnos_items::ids::MAX_NUM).unwrap_or(0);
    view.items
        .range(lo..=hi.max(lo))
        .map(|(_, r)| r)
        .filter(|r| !r.voided)
}

/// One asset's readings (all meters), oldest first, and the ids of the ones
/// a later reading corrects.
pub struct AssetReadings<'v> {
    pub list: Vec<&'v ItemState>,
    pub corrected: BTreeSet<u64>,
}

impl<'v> AssetReadings<'v> {
    fn new(mut list: Vec<&'v ItemState>, off: &OffsetFn) -> Self {
        let corrected = list
            .iter()
            .filter_map(|r| text(r, "corrects").and_then(|c| ref_id(c, READING_PREFIX)))
            .collect();
        list.sort_by_key(|r| (reading_at(r, off), r.id));
        AssetReadings { list, corrected }
    }

    /// The latest reading of `meter` that no reading corrects.
    pub fn latest(&self, meter: &str) -> Option<&'v ItemState> {
        self.list
            .iter()
            .rev()
            .find(|r| text(r, "meter") == Some(meter) && !self.corrected.contains(&r.id))
            .copied()
    }
}

/// The readings of one asset, in one pass over the readings.
pub fn asset_readings<'v>(view: &'v View, asset: u64, off: &OffsetFn) -> AssetReadings<'v> {
    let name = display(asset);
    AssetReadings::new(
        readings(view)
            .filter(|r| text(r, "asset") == Some(name.as_str()))
            .collect(),
        off,
    )
}

/// Every asset's readings, in one pass over the readings (for registries
/// that read many assets): asset id text -> its readings.
pub fn readings_by_asset<'v>(
    view: &'v View,
    off: &OffsetFn,
) -> BTreeMap<String, AssetReadings<'v>> {
    group_readings(readings(view), off)
}

/// [`readings_by_asset`] over readings already picked out (copied out of the
/// view, say, so the sort runs outside the store's lock).
pub fn group_readings<'v>(
    picked: impl Iterator<Item = &'v ItemState>,
    off: &OffsetFn,
) -> BTreeMap<String, AssetReadings<'v>> {
    let mut m: BTreeMap<String, Vec<&ItemState>> = BTreeMap::new();
    for r in picked {
        if let Some(a) = text(r, "asset") {
            m.entry(a.to_owned()).or_default().push(r);
        }
    }
    m.into_iter()
        .map(|(k, v)| (k, AssetReadings::new(v, off)))
        .collect()
}

/// The asset's meter definitions: name -> (unit, kind).
pub fn meter_defs(asset: &ItemState) -> BTreeMap<String, (String, String)> {
    asset
        .fields
        .get("meter_defs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|d| {
            Some((
                d.get("name")?.as_str()?.to_owned(),
                (
                    d.get("unit")?.as_str()?.to_owned(),
                    d.get("kind")?.as_str()?.to_owned(),
                ),
            ))
        })
        .collect()
}

/// The latest reading of `meter` on `asset` that no reading corrects.
pub fn latest<'v>(
    view: &'v View,
    asset: u64,
    meter: &str,
    off: &OffsetFn,
) -> Option<&'v ItemState> {
    asset_readings(view, asset, off).latest(meter)
}

fn source_type(r: &ItemState) -> &str {
    r.fields
        .get("source")
        .and_then(|s| s.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("manual")
}

fn confidence(r: &ItemState) -> f64 {
    r.fields
        .get("confidence")
        .and_then(Value::as_f64)
        .unwrap_or(if source_type(r) == "manual" { 1.0 } else { 0.0 })
}

/// Where the asset is (§5.2), from its location readings oldest first:
/// - a manual reading always sets it (`confirmed: true`);
/// - a non-manual reading that names the same place keeps it and ends any
///   run of disagreeing readings;
/// - one that names another place moves it when its confidence is at least
///   [`LOCATION_MIN_CONFIDENCE`], or when, with it, [`LOCATION_STREAK`]
///   readings in a row name that place within any [`LOCATION_WINDOW_MS`]
///   (a sliding window: older readings of the run drop out of it);
///   it is then `confirmed: false`;
/// - with no location yet, the first reading that names a place sets it;
/// - a reading with only a GPS fix and no place never moves it.
pub fn location(rs: &AssetReadings<'_>, off: &OffsetFn) -> Option<Value> {
    let mut cur: Option<(&ItemState, bool)> = None;
    // the run of disagreeing readings: the place they name and their times
    let mut run: Option<(String, VecDeque<i64>)> = None;
    for r in rs
        .list
        .iter()
        .filter(|r| text(r, "meter") == Some(LOCATION_METER) && !rs.corrected.contains(&r.id))
    {
        let Some(place) = text(r, "place") else {
            continue;
        };
        let manual = source_type(r) == "manual";
        let agrees = cur.is_some_and(|(c, _)| text(c, "place") == Some(place));
        if manual || cur.is_none() {
            cur = Some((r, manual));
            run = None;
            continue;
        }
        if agrees {
            run = None;
            continue;
        }
        if confidence(r) >= LOCATION_MIN_CONFIDENCE {
            cur = Some((r, false));
            run = None;
            continue;
        }
        let at = reading_at(r, off);
        let (p, mut times) = match run.take() {
            Some((p, t)) if p == place => (p, t),
            _ => (place.to_owned(), VecDeque::new()),
        };
        times.push_back(at);
        while times.front().is_some_and(|f| at - f > LOCATION_WINDOW_MS) {
            times.pop_front();
        }
        if times.len() >= LOCATION_STREAK {
            cur = Some((r, false));
        } else {
            run = Some((p, times));
        }
    }
    cur.map(|(r, confirmed)| {
        json!({
            "place": text(r, "place"),
            "since": reading_when(r, off),
            "source": source_type(r),
            "confirmed": confirmed,
            "reading": display(r.id),
        })
    })
}

/// The identity values of an asset that the owner has not confirmed: each of
/// serial, plate and VIN that is set, was last written by someone other than
/// him (a passkey, or his own typing in the Portal), and has not been checked
/// since. Nothing of the values is kept or compared: only the order of writes.
pub fn unchecked(view: &View, it: &ItemState) -> Vec<&'static str> {
    let wrote = |ptr: &str| {
        it.history
            .iter()
            .rev()
            .find(|h| h.ev.changed().iter().any(|p| p == ptr))
    };
    let checked = wrote("/fields/checked").map(|h| h.seq);
    let by_owner = |meta: &flynnos_items::model::Meta| {
        let role = view
            .journal
            .get(&meta.rc)
            .and_then(|j| j.blob.get("role"))
            .and_then(Value::as_str);
        role == Some("owner") || (role == Some("human") && meta.session.starts_with("portal:"))
    };
    let vin = it.fields.get("external_ids").and_then(|e| e.get("vin"));
    [
        ("serial", "serial", it.fields.get("serial")),
        ("plate", "plate", it.fields.get("plate")),
        ("vin", "external_ids", vin),
    ]
    .into_iter()
    .filter(|(_, field, value)| {
        value.is_some()
            && wrote(&format!("/fields/{field}"))
                .is_some_and(|w| !by_owner(&w.meta) && checked.is_none_or(|c| c < w.seq))
    })
    .map(|(name, ..)| name)
    .collect()
}

/// Does this asset wait for the owner's confirm? One that an importer found
/// does not (the Review stack has those); any other does until it is
/// confirmed, and again when an identity value changed after that.
pub fn waits_for_owner(view: &View, it: &ItemState) -> bool {
    !it.voided
        && !it.fields.contains_key("import")
        && text(it, "confirm") != Some("ignored")
        && (text(it, "confirm") != Some("confirmed") || !unchecked(view, it).is_empty())
}

/// The computed fields of one item.
pub fn computed(view: &View, it: &ItemState, off: &OffsetFn) -> Map<String, Value> {
    let mut m = Map::new();
    if it.kind == crate::kinds::READING {
        let me = display(it.id);
        if let Some(by) = readings(view).find(|r| text(r, "corrects") == Some(me.as_str())) {
            m.insert("corrected_by".into(), json!(display(by.id)));
        }
        return m;
    }
    if it.kind != ASSET {
        return m;
    }
    let rs = asset_readings(view, it.id, off);
    asset_fields(view, it, &rs, off, &mut m);
    m
}

/// An asset's `meters`, `location` and `log`, from its readings.
pub fn asset_fields(
    view: &View,
    it: &ItemState,
    rs: &AssetReadings<'_>,
    off: &OffsetFn,
    m: &mut Map<String, Value>,
) {
    let mut meters = Map::new();
    for name in meter_defs(it).keys() {
        if let Some(r) = rs.latest(name) {
            let mut e = json!({"reading": display(r.id), "at": reading_when(r, off)});
            if let Some(v) = r.fields.get("value") {
                e["value"] = v.clone();
            }
            if let Some(u) = text(r, "unit") {
                e["unit"] = json!(u);
            }
            meters.insert(name.clone(), e);
        }
    }
    if !meters.is_empty() {
        m.insert("meters".into(), Value::Object(meters));
    }
    if let Some(l) = location(rs, off) {
        m.insert("location".into(), l);
    }
    let mut log: Vec<u64> = view
        .inbound
        .get(&it.id)
        .map(|s| {
            s.iter()
                .filter(|(t, from)| t == "about" && view.items.get(from).is_some_and(|x| !x.voided))
                .map(|(_, f)| *f)
                .collect()
        })
        .unwrap_or_default();
    log.sort_by_key(|f| std::cmp::Reverse(view.items.get(f).map_or(0, |x| x.updated.t)));
    if !log.is_empty() {
        m.insert(
            "log".into(),
            json!(
                log.into_iter()
                    .take(LOG_MAX)
                    .map(display)
                    .collect::<Vec<_>>()
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_time_has_the_zone_offset() {
        let phx: OffsetFn = Arc::new(|_| -7 * 3600);
        let t = when_ms("2026-12-06T17:00:00Z").unwrap();
        assert_eq!(local_text(t, &phx), "2026-12-06T10:00:00-07:00");
        assert_eq!(local_text(t, &utc()), "2026-12-06T17:00:00Z");
        let east: OffsetFn = Arc::new(|_| 9 * 3600 + 1800);
        assert_eq!(local_text(t, &east), "2026-12-07T02:30:00+09:30");
    }

    #[test]
    fn whens_round_trip() {
        let t = when_ms("2026-12-06T17:00:00Z").unwrap();
        assert_eq!(when_text(t), "2026-12-06T17:00:00Z");
        assert_eq!(when_ms("2026-12-06T10:00-07:00[America/Phoenix]"), Some(t));
        assert_eq!(when_ms("2026-12-06"), Some(t - 17 * 3_600_000));
    }
}
