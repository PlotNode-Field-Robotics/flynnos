//! The assets plugin's ops (tickets-spec §5, §8.2). Each turns into the one
//! core op it stands for, which then runs through the same planner, CLU
//! rules and single commit as any other op: the plugin never writes.
//!
//! - `add_meter {id, name, unit, kind}` -> `update` of the asset's
//!   `meter_defs`;
//! - `record_meter {asset, meter, value, ...}` -> `create` of a reading
//!   (merge-safe: it may go to `apply` without a plan);
//! - `locate {asset, place, confidence?}` -> `create` of a location reading:
//!   manual from a person or the owner, source `agent` from an agent (FT-958);
//! - `record_location {asset, place?, gps?, source, confidence?}` ->
//!   `create` of a location reading from a radio, a photo or a device;
//! - `assess {id, confidence}` with `reason` -> `update` of `review`;
//! - `confirm {id}` / `ignore {id}` -> `update` of `confirm` (AS-002 says
//!   when a non-owner may confirm);
//! - `import_asset {source, external_id, fields}` -> `create` of an
//!   unconfirmed asset, or, when one came from the same source and id
//!   before, `update` of its `import.seen_at` (no duplicate);
//! - `add_asset {fields, ids, place, meters, photos, links}` -> the one op
//!   that stands for several: the asset's `create` and the meters, readings,
//!   location, files and links that go with it. It never confirms.

use crate::computed::{
    OffsetFn, asset_readings, reading_at, ref_id, text, utc, when_ms_in, when_text,
};
use crate::kinds::{
    ASSET, ASSET_PREFIX, LOCATION_METER, METER_KINDS, PLACE, PLACE_PREFIX, READING, READING_PREFIX,
    UNITS,
};
use flynnos_items::ids::display;
use flynnos_items::model::ItemState;
use flynnos_items::plan::parse_id;
use flynnos_items::schema::Problem;
use flynnos_tron::{OpCtx, OpSpec, Role};
use serde_json::{Map, Value, json};

/// FT-959/FT-1019: every asset op names the asset `asset`, as record_meter
/// and locate do; add_meter, assess, confirm and ignore also take `id`, and
/// add_meter takes `meter` for `name`. The alias is moved to the long-standing
/// key; a call that sends both keeps its `id`.
fn alias_asset(op: &Value, meter_too: bool) -> Value {
    let mut o = op.clone();
    if let Some(m) = o.as_object_mut() {
        if !m.contains_key("id")
            && let Some(a) = m.remove("asset")
        {
            m.insert("id".into(), a);
        }
        if meter_too
            && !m.contains_key("name")
            && let Some(x) = m.remove("meter")
        {
            m.insert("name".into(), x);
        }
    }
    o
}

/// FT-1019: the other way round, for the ops that name the asset `asset`
/// (record_meter, locate, record_location): `id` also names it, and
/// record_meter takes `name` for `meter`. A call that sends both keeps its
/// `asset` and `meter`.
fn alias_to_asset(op: &Value, meter_too: bool) -> Value {
    let mut o = op.clone();
    if let Some(m) = o.as_object_mut() {
        if !m.contains_key("asset")
            && let Some(a) = m.remove("id")
        {
            m.insert("asset".into(), a);
        }
        if meter_too
            && !m.contains_key("meter")
            && let Some(x) = m.remove("name")
        {
            m.insert("meter".into(), x);
        }
    }
    o
}

fn bad(path: String, msg: impl Into<String>) -> Problem {
    Problem::new(path, "invalid_argument", msg)
}

fn only_keys(o: &Map<String, Value>, allowed: &[&str], path: &str) -> Vec<Problem> {
    o.keys()
        .filter(|k| !allowed.contains(&k.as_str()))
        .map(|k| {
            bad(format!("{path}/{k}"), format!("unknown property {k}"))
                .fix(format!("allowed: {}", allowed.join(", ")))
        })
        .collect()
}

fn str_arg<'a>(o: &'a Map<String, Value>, k: &str, path: &str, errs: &mut Vec<Problem>) -> &'a str {
    match o.get(k).and_then(Value::as_str) {
        Some(s) => s,
        None => {
            errs.push(bad(
                format!("{path}/{k}"),
                format!("{k} is required (a string)"),
            ));
            ""
        }
    }
}

/// The live item `s` names, if it is of `kind`; else a located problem.
fn live<'v>(
    ctx: &OpCtx<'v>,
    s: &str,
    prefix: &str,
    kind: &str,
    at: String,
) -> Result<&'v ItemState, Problem> {
    ref_id(s, prefix)
        .and_then(|id| ctx.view.items.get(&id))
        .filter(|it| !it.voided && it.kind == kind)
        .ok_or_else(|| {
            Problem::new(at, "not_found", format!("{s:?} is not a live {kind}")).fix(format!(
                "an id like \"{prefix}-7\"; find {{\"kinds\":[\"{kind}\"]}}"
            ))
        })
}

/// An item an op names: live now, or created earlier in this batch and
/// named by its `$handle` (FT-959), with its meters as the batch's earlier
/// ops leave them.
struct Named<'v> {
    /// `None` for an item this batch creates.
    live: Option<&'v ItemState>,
    defs: Vec<Value>,
}

impl Named<'_> {
    /// meter name -> (unit, kind)
    fn defs(&self) -> std::collections::BTreeMap<String, (String, String)> {
        self.defs
            .iter()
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
}

fn is_op(o: &Value, name: &str) -> bool {
    o.get("op").and_then(Value::as_str) == Some(name)
}

/// `defs` after the batch's earlier updates of the item `id`: the last one
/// that set or unset `meter_defs` wins.
fn after_updates(ctx: &OpCtx<'_>, id: &str, mut defs: Vec<Value>) -> Vec<Value> {
    for o in ctx.done {
        if is_op(o, "update")
            && o.get("id")
                .and_then(Value::as_str)
                // a `$handle` is matched as written; an item id in any case
                .is_some_and(|x| x == id || (!id.starts_with('$') && x.eq_ignore_ascii_case(id)))
        {
            if let Some(d) = o.get("set").and_then(|f| f.get("meter_defs")) {
                defs = d.as_array().cloned().unwrap_or_default();
            }
            if o.get("unset")
                .and_then(Value::as_array)
                .is_some_and(|u| u.iter().any(|k| k == "meter_defs"))
            {
                defs.clear();
            }
        }
    }
    defs
}

/// The meters of the item `$handle` names, as the batch's earlier ops leave
/// them: its create's `meter_defs`, then the last update that set them.
fn pending(ctx: &OpCtx<'_>, s: &str, kind: &str) -> Option<Vec<Value>> {
    if !s.starts_with('$') {
        return None;
    }
    let c = ctx.done.iter().find(|o| {
        is_op(o, "create")
            && o.get("as").and_then(Value::as_str) == Some(s)
            && o.get("kind").and_then(Value::as_str) == Some(kind)
    })?;
    let defs = c
        .get("fields")
        .and_then(|f| f.get("meter_defs"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Some(after_updates(ctx, s, defs))
}

/// The op with the item ids under `keys` in their canonical form, so an id
/// as typed (` as-7 `) reads as `AS-7` here as everywhere (FT-940): the
/// reading stores what the handler was given. A `$handle`, and anything that
/// is not an id, stays as sent.
fn typed_ids(ctx: &OpCtx<'_>, mut op: Value, keys: &[&str]) -> Value {
    if let Some(o) = op.as_object_mut() {
        for k in keys {
            if let Some(Value::String(s)) = o.get_mut(*k)
                && let Ok(id) = parse_id(ctx.schema, s)
            {
                *s = display(id);
            }
        }
    }
    op
}

/// Like [`live`], and also the `$handle` of an item of `kind` made earlier
/// in this batch.
fn named<'v>(
    ctx: &OpCtx<'v>,
    s: &str,
    prefix: &str,
    kind: &str,
    at: String,
) -> Result<Named<'v>, Problem> {
    if s.starts_with('$') {
        return pending(ctx, s, kind)
            .map(|defs| Named { live: None, defs })
            .ok_or_else(|| {
                Problem::new(
                    at,
                    "not_found",
                    format!("{s:?} is not a {kind} created earlier in this plan"),
                )
                .fix(format!(
                    "create the {kind} first with \"as\":\"{s}\", or name an id like \"{prefix}-7\""
                ))
            });
    }
    live(ctx, s, prefix, kind, at).map(|it| {
        let defs = it
            .fields
            .get("meter_defs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Named {
            live: Some(it),
            defs: after_updates(ctx, &display(it.id), defs),
        }
    })
}

/// The version an op on `it` expects: the one the caller sent, else the
/// one it has now.
fn version(o: &Map<String, Value>, it: &ItemState) -> Value {
    o.get("expected_version")
        .cloned()
        .unwrap_or_else(|| json!(format!("v:{}", it.version)))
}

fn update(o: &Map<String, Value>, it: &ItemState, set: Value) -> Value {
    json!({"op": "update", "id": display(it.id), "expected_version": version(o, it), "set": set})
}

fn add_meter(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let op = &typed_ids(ctx, alias_asset(op, true), &["id"]);
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let mut errs = only_keys(
        &o,
        &["op", "id", "expected_version", "name", "unit", "kind"],
        path,
    );
    let id = str_arg(&o, "id", path, &mut errs);
    let name = str_arg(&o, "name", path, &mut errs);
    let unit = str_arg(&o, "unit", path, &mut errs);
    let kind = str_arg(&o, "kind", path, &mut errs);
    if !name.is_empty() && !crate::kinds::is_slug(name) {
        errs.push(bad(
            format!("{path}/name"),
            "a meter name is a slug: odometer, runtime-hours, firmware",
        ));
    }
    if !unit.is_empty() && !UNITS.contains(&unit) {
        errs.push(bad(
            format!("{path}/unit"),
            format!("unit is one of {}", UNITS.join(", ")),
        ));
    }
    if !kind.is_empty() && !METER_KINDS.contains(&kind) {
        errs.push(bad(
            format!("{path}/kind"),
            format!("kind is one of {}", METER_KINDS.join(", ")),
        ));
    }
    if (unit == "text") != (kind == "text") && !unit.is_empty() && !kind.is_empty() {
        errs.push(
            bad(
                format!("{path}/unit"),
                "a text meter has unit text, and only a text meter does",
            )
            .fix("{\"kind\":\"text\",\"unit\":\"text\"} for firmware, ip or hostname"),
        );
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    let a = named(ctx, id, ASSET_PREFIX, ASSET, format!("{path}/id")).map_err(|p| vec![p])?;
    if a.defs().contains_key(name) {
        return Err(vec![Problem::new(
            format!("{path}/name"),
            "illegal_state",
            format!("{id} already has a meter {name}"),
        )]);
    }
    let mut defs = a.defs;
    defs.push(json!({"name": name, "unit": unit, "kind": kind}));
    Ok(match a.live {
        Some(a) => update(&o, a, json!({"meter_defs": defs})),
        // an item this batch creates has no version yet
        None => json!({"op": "update", "id": id, "set": {"meter_defs": defs}}),
    })
}

/// Keys a reading op passes through to the reading as they are.
const READING_KEYS: &[&str] = &["at", "note", "blob", "confidence", "corrects"];

fn reading_fields(o: &Map<String, Value>, asset: &str, meter: &str) -> Map<String, Value> {
    let mut f = Map::new();
    f.insert("asset".into(), json!(asset));
    f.insert("meter".into(), json!(meter));
    for k in READING_KEYS {
        if let Some(v) = o.get(*k) {
            f.insert((*k).into(), v.clone());
        }
    }
    // FT-961: a time with an offset is stored as the same instant in UTC,
    // one shape whatever offset was typed (a bare date stays a date); reads
    // show it in the home zone
    if let Some(at) = o.get("at").and_then(Value::as_str)
        && at.len() != 10
        && let Some(ms) = crate::computed::when_ms(at)
    {
        f.insert("at".into(), json!(when_text(ms)));
    }
    f
}

/// A correction without its own `at` takes the corrected reading's.
fn inherit_at(ctx: &OpCtx<'_>, f: &mut Map<String, Value>) {
    if f.contains_key("at") {
        return;
    }
    let old = f
        .get("corrects")
        .and_then(Value::as_str)
        .and_then(|c| ref_id(c, READING_PREFIX))
        .and_then(|id| ctx.view.items.get(&id));
    if let Some(r) = old {
        // FT-960: a reading with no `at` was taken when it was recorded; the
        // correction takes that instant, not the time it is itself recorded
        let at = text(r, "at")
            .map(str::to_owned)
            .unwrap_or_else(|| when_text(r.created.t));
        f.insert("at".into(), json!(at));
    }
}

fn create_reading(f: Map<String, Value>) -> Value {
    json!({"op": "create", "kind": READING, "fields": f})
}

struct Last {
    at: i64,
    value: f64,
    /// `None` for a reading an earlier op of this batch records.
    id: Option<u64>,
}

/// The latest reading of `meter` on `asset` that no reading corrects, the
/// batch's earlier ops included (FT-1588). Of two at one instant, the batch's
/// is later than a stored one.
fn last_reading(
    ctx: &OpCtx<'_>,
    live: Option<&ItemState>,
    asset: &str,
    meter: &str,
    off: &OffsetFn,
) -> Option<Last> {
    let batch: Vec<&Value> = ctx
        .done
        .iter()
        .filter(|o| is_op(o, "create") && o.get("kind").and_then(Value::as_str) == Some(READING))
        .filter_map(|o| o.get("fields"))
        .collect();
    let corrected: Vec<u64> = batch
        .iter()
        .filter_map(|f| f.get("corrects").and_then(Value::as_str))
        .filter_map(|c| ref_id(c, READING_PREFIX))
        .collect();
    let stored = live.and_then(|a| {
        let rs = asset_readings(ctx.view, a.id, off);
        rs.list
            .iter()
            .rev()
            .find(|r| {
                text(r, "meter") == Some(meter)
                    && !rs.corrected.contains(&r.id)
                    && !corrected.contains(&r.id)
            })
            .and_then(|r| {
                Some(Last {
                    at: reading_at(r, off),
                    value: r.fields.get("value")?.as_f64()?,
                    id: Some(r.id),
                })
            })
    });
    let is = |f: &Value, k: &str, v: &str| f.get(k).and_then(Value::as_str) == Some(v);
    let pending = batch
        .iter()
        .filter(|f| is(f, "asset", asset) && is(f, "meter", meter))
        .filter_map(|f| {
            Some(Last {
                at: f
                    .get("at")
                    .and_then(Value::as_str)
                    .and_then(|s| when_ms_in(s, off))
                    .unwrap_or(ctx.now),
                value: f.get("value")?.as_f64()?,
                id: None,
            })
        });
    // max_by_key keeps the last of equals
    stored.into_iter().chain(pending).max_by_key(|l| l.at)
}

fn record_meter(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let o = typed_ids(ctx, alias_to_asset(op, true), &["asset", "corrects"])
        .as_object()
        .cloned()
        .unwrap_or_default();
    let mut errs = only_keys(
        &o,
        &[
            "op",
            "kind",
            "asset",
            "meter",
            "value",
            "unit",
            "at",
            "source",
            "note",
            "blob",
            "confidence",
            "corrects",
            "reset",
        ],
        path,
    );
    let asset = str_arg(&o, "asset", path, &mut errs);
    let meter = str_arg(&o, "meter", path, &mut errs);
    if meter == LOCATION_METER {
        errs.push(
            bad(
                format!("{path}/meter"),
                "a location is recorded with locate or record_location",
            )
            .fix("{\"op\":\"locate\",\"asset\":\"AS-7\",\"place\":\"PL-2\"}"),
        );
    }
    if !o.contains_key("value") {
        errs.push(bad(format!("{path}/value"), "value is required"));
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    let a = named(ctx, asset, ASSET_PREFIX, ASSET, format!("{path}/asset")).map_err(|p| vec![p])?;
    let defs = a.defs();
    let Some((unit, mkind)) = defs.get(meter).cloned() else {
        let have: Vec<String> = defs.keys().cloned().collect();
        return Err(vec![
            Problem::new(
                format!("{path}/meter"),
                "not_found",
                format!("{asset} has no meter {meter:?} (it has: {})", have.join(", ")),
            )
            .fix(format!(
                "add it first: {{\"op\":\"add_meter\",\"id\":\"{asset}\",\"name\":\"{meter}\",\"unit\":\"mi\",\"kind\":\"counter\"}}"
            )),
        ]);
    };
    // FT-960: a value of the wrong type names the meter's kind; a counter
    // never goes down unless the reading is a reset or a correction
    let v = &o["value"];
    let type_ok = match mkind.as_str() {
        "text" => v.is_string(),
        _ => v.is_number(),
    };
    if !type_ok {
        return Err(vec![
            bad(
                format!("{path}/value"),
                format!(
                    "{meter} is a {mkind} meter: it takes {}",
                    if mkind == "text" {
                        "a string"
                    } else {
                        "a number"
                    }
                ),
            )
            .fix("send a value of that type"),
        ]);
    }
    if mkind == "counter"
        && o.get("reset") != Some(&json!(true))
        && !o.contains_key("corrects")
        && let Some(new) = v.as_f64()
    {
        // FT-1587: a bare date is the start of that day at home (F-013)
        let off = ctx.schema.home_zone(READING).unwrap_or_else(utc);
        let new_at = o
            .get("at")
            .and_then(Value::as_str)
            .and_then(|s| when_ms_in(s, &off))
            .unwrap_or(ctx.now);
        if let Some(last) = last_reading(ctx, a.live, asset, meter, &off)
            && new < last.value
            && new_at >= last.at
        {
            let old = last.value;
            let (from, wrong) = match last.id {
                Some(id) => {
                    let id = display(id);
                    (
                        id.clone(),
                        format!("if {id} was wrong, send corrects: \"{id}\""),
                    )
                }
                None => (
                    "an earlier op in this plan".to_owned(),
                    "if that one was wrong, leave it out".to_owned(),
                ),
            };
            return Err(vec![
                Problem::new(
                    format!("{path}/value"),
                    "invalid_argument",
                    format!(
                        "{asset} {meter} is a counter: it goes from {old} ({from}) down to {new}, and a counter only goes up"
                    ),
                )
                .fix(format!(
                    "if the counter was reset, send reset: true; {wrong}"
                )),
            ]);
        }
    }
    let mut f = reading_fields(&o, asset, meter);
    f.insert("value".into(), o["value"].clone());
    f.insert(
        "unit".into(),
        o.get("unit").cloned().unwrap_or_else(|| json!(unit)),
    );
    f.insert(
        "source".into(),
        // by default a person's or an agent's reading is manual; a
        // connector's comes from its device (AS-004 keeps manual for people)
        o.get("source").cloned().unwrap_or_else(
            || json!({"type": if ctx.who.role() == Role::Connector { "device" } else { "manual" }}),
        ),
    );
    if let Some(r) = o.get("reset") {
        f.insert("reset".into(), r.clone());
    }
    inherit_at(ctx, &mut f);
    Ok(create_reading(f))
}

fn locate(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let o = typed_ids(
        ctx,
        alias_to_asset(op, false),
        &["asset", "place", "corrects"],
    )
    .as_object()
    .cloned()
    .unwrap_or_default();
    let mut errs = only_keys(
        &o,
        &[
            "op",
            "kind",
            "asset",
            "place",
            "at",
            "note",
            "corrects",
            "confidence",
        ],
        path,
    );
    let asset = str_arg(&o, "asset", path, &mut errs);
    let place = str_arg(&o, "place", path, &mut errs);
    if !errs.is_empty() {
        return Err(errs);
    }
    let mut errs = Vec::new();
    if let Err(p) = named(ctx, asset, ASSET_PREFIX, ASSET, format!("{path}/asset")) {
        errs.push(p);
    }
    if let Err(p) = named(ctx, place, PLACE_PREFIX, PLACE, format!("{path}/place")) {
        errs.push(p);
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    let mut f = reading_fields(&o, asset, LOCATION_METER);
    f.insert("place".into(), json!(place));
    // FT-958: a person's locate is manual and sure; an agent's is its own
    // guess (source agent), shown unconfirmed until a person says so
    if matches!(
        ctx.who.role(),
        Role::Agent | Role::FormAgent | Role::AcceptAgent
    ) {
        let c = o
            .get("confidence")
            .cloned()
            .unwrap_or(json!(crate::computed::LOCATION_MIN_CONFIDENCE));
        f.insert("source".into(), json!({"type": "agent"}));
        f.insert("confidence".into(), c);
    } else {
        f.insert("source".into(), json!({"type": "manual"}));
        f.insert("confidence".into(), json!(1));
    }
    inherit_at(ctx, &mut f);
    Ok(create_reading(f))
}

fn record_location(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let o = typed_ids(
        ctx,
        alias_to_asset(op, false),
        &["asset", "place", "corrects"],
    )
    .as_object()
    .cloned()
    .unwrap_or_default();
    let mut errs = only_keys(
        &o,
        &[
            "op",
            "kind",
            "asset",
            "place",
            "gps",
            "at",
            "source",
            "note",
            "blob",
            "confidence",
            "corrects",
        ],
        path,
    );
    let asset = str_arg(&o, "asset", path, &mut errs);
    if !o.contains_key("source") {
        errs.push(
            bad(
                format!("{path}/source"),
                "source is required: where the fix came from",
            )
            .fix("{\"type\":\"radio\",\"receiver\":\"AS-3\",\"rssi_dbm\":-87}"),
        );
    }
    if o.get("source")
        .and_then(|x| x.get("type"))
        .and_then(Value::as_str)
        == Some("manual")
    {
        errs.push(
            bad(
                format!("{path}/source/type"),
                "a manual location is recorded with locate",
            )
            .fix("{\"op\":\"locate\",\"asset\":\"AS-7\",\"place\":\"PL-2\"}"),
        );
    }
    if !o.contains_key("place") && !o.contains_key("gps") {
        errs.push(bad(
            format!("{path}/place"),
            "a location reading names a place, a gps fix, or both",
        ));
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    named(ctx, asset, ASSET_PREFIX, ASSET, format!("{path}/asset")).map_err(|p| vec![p])?;
    let mut f = reading_fields(&o, asset, LOCATION_METER);
    for k in ["place", "gps", "source"] {
        if let Some(v) = o.get(k) {
            f.insert(k.into(), v.clone());
        }
    }
    inherit_at(ctx, &mut f);
    Ok(create_reading(f))
}

fn asset_of<'v>(ctx: &OpCtx<'v>, o: &Map<String, Value>) -> Result<&'v ItemState, Vec<Problem>> {
    let mut errs = Vec::new();
    let id = str_arg(o, "id", ctx.path, &mut errs);
    if !errs.is_empty() {
        return Err(errs);
    }
    live(ctx, id, ASSET_PREFIX, ASSET, format!("{}/id", ctx.path)).map_err(|p| vec![p])
}

fn assess(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let op = &typed_ids(ctx, alias_asset(op, false), &["id"]);
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let mut errs = only_keys(
        &o,
        &["op", "kind", "id", "expected_version", "confidence"],
        path,
    );
    let c = o.get("confidence").and_then(Value::as_f64);
    if !c.is_some_and(|c| (0.0..=1.0).contains(&c)) {
        errs.push(bad(
            format!("{path}/confidence"),
            "confidence is a number from 0 to 1",
        ));
    }
    let reason = ctx.reason.unwrap_or("").trim();
    if reason.is_empty() {
        errs.push(
            bad(format!("{path}/reason"), "assess needs a reason: why this confidence")
                .fix("{\"op\":\"assess\",\"id\":\"AS-7\",\"confidence\":0.95,\"reason\":\"serial matches the receipt\"}"),
        );
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    let a = asset_of(ctx, &o)?;
    let reason: String = reason.chars().take(300).collect();
    let review = json!({
        "confidence": o["confidence"].clone(),
        "reason": reason,
        "by": ctx.who.actor().agent,
        "at": when_text(ctx.now),
    });
    Ok(update(&o, a, json!({"review": review})))
}

fn set_confirm(ctx: &OpCtx<'_>, op: &Value, to: &str) -> Result<Value, Vec<Problem>> {
    let op = &typed_ids(ctx, alias_asset(op, false), &["id"]);
    let o = op.as_object().cloned().unwrap_or_default();
    let errs = only_keys(&o, &["op", "kind", "id", "expected_version"], ctx.path);
    if !errs.is_empty() {
        return Err(errs);
    }
    let a = asset_of(ctx, &o)?;
    // the owner's confirm also records the check, so it may be said again:
    // an agent may have changed the serial or the plate since. It names the
    // version too: an unchanged value is no write, and two checks can fall in
    // one second
    if to == "confirmed" && ctx.who.role() == Role::Owner {
        let checked = format!("{} v:{}", when_text(ctx.now), a.version);
        return Ok(update(&o, a, json!({"confirm": to, "checked": checked})));
    }
    if text(a, "confirm") == Some(to) {
        return Err(vec![Problem::new(
            format!("{}/id", ctx.path),
            "illegal_state",
            format!("{} is {to} already", display(a.id)),
        )]);
    }
    Ok(update(&o, a, json!({"confirm": to})))
}

fn confirm(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    set_confirm(ctx, op, "confirmed")
}

fn ignore(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    if ctx.who.role() != Role::Owner && ctx.reason.is_none_or(|r| r.trim().is_empty()) {
        return Err(vec![
            Problem::new(
                format!("{}/reason", ctx.path),
                "not_permitted",
                "an agent ignoring an asset says why",
            )
            .fix("add \"reason\": \"a phone of a guest, seen once\""),
        ]);
    }
    set_confirm(ctx, op, "ignored")
}

/// Fields an import may not set: the review is Claude's and the owner's.
const IMPORT_RESERVED: &[&str] = &["confirm", "review", "import", "checked"];

fn import_asset(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let mut errs = only_keys(
        &o,
        &["op", "kind", "source", "external_id", "seen_at", "fields"],
        path,
    );
    let source = str_arg(&o, "source", path, &mut errs);
    let ext = str_arg(&o, "external_id", path, &mut errs);
    if !source.is_empty() && !crate::kinds::is_slug(source) {
        errs.push(bad(
            format!("{path}/source"),
            "source is a slug: ha, eero, victron",
        ));
    }
    if ext.is_empty() || ext.chars().count() > 200 {
        errs.push(bad(
            format!("{path}/external_id"),
            "external_id is 1 to 200 characters",
        ));
    }
    let fields = match o.get("fields") {
        None => Map::new(),
        Some(Value::Object(f)) => f.clone(),
        Some(_) => {
            errs.push(bad(format!("{path}/fields"), "fields is an object"));
            Map::new()
        }
    };
    for k in IMPORT_RESERVED {
        if fields.contains_key(*k) {
            errs.push(bad(
                format!("{path}/fields/{k}"),
                format!("an import cannot set {k}: it arrives unconfirmed and is assessed after"),
            ));
        }
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    let seen = o
        .get("seen_at")
        .cloned()
        .unwrap_or_else(|| json!(when_text(ctx.now)));
    let import = json!({"source": source, "external_id": ext, "seen_at": seen});
    // seen before: refresh seen_at only, never a second asset (§5.3). The
    // same import identity first; else an asset whose external_ids already
    // hold this id for this source (made by hand, then imported). AS-009
    // keeps it to one under the writer lock.
    let lo = flynnos_items::ids::make_id(ASSET_PREFIX, 1);
    let hi = flynnos_items::ids::make_id(ASSET_PREFIX, flynnos_items::ids::MAX_NUM);
    if let (Some(lo), Some(hi)) = (lo, hi) {
        let live = || {
            ctx.view
                .items
                .range(lo..=hi)
                .map(|(_, a)| a)
                .filter(|a| !a.voided)
        };
        let same_import = live().find(|a| {
            a.fields.get("import").is_some_and(|i| {
                i.get("source").and_then(Value::as_str) == Some(source)
                    && i.get("external_id").and_then(Value::as_str) == Some(ext)
            })
        });
        let key = crate::kinds::external_key(source);
        let same_external = || {
            key.and_then(|k| {
                live().find(|a| {
                    !a.fields.contains_key("import")
                        && a.fields
                            .get("external_ids")
                            .and_then(|e| e.get(k))
                            .and_then(Value::as_str)
                            == Some(ext)
                })
            })
        };
        if let Some(a) = same_import.or_else(same_external) {
            return Ok(update(&o, a, json!({"import": import})));
        }
    }
    if !fields.contains_key("name") {
        return Err(vec![bad(
            format!("{path}/fields/name"),
            "a new asset needs fields.name",
        )]);
    }
    let mut f = fields;
    f.insert("confirm".into(), json!("unconfirmed"));
    f.insert("import".into(), import);
    Ok(json!({"op": "create", "kind": ASSET, "fields": f}))
}

/// Fields `add_asset` may not set: it adds the asset unreviewed, and a
/// confirm comes after (the owner, or another agent under AS-002).
const ADD_RESERVED: &[&str] = &["confirm", "review", "checked", "import"];

/// The entries of the list `key` of an `add_asset`, each an object.
fn entries(
    o: &mut Map<String, Value>,
    key: &str,
    path: &str,
    errs: &mut Vec<Problem>,
) -> Vec<(usize, Map<String, Value>)> {
    let list = match o.remove(key) {
        None => return Vec::new(),
        Some(Value::Array(l)) => l,
        Some(_) => {
            errs.push(bad(format!("{path}/{key}"), format!("{key} is a list")));
            return Vec::new();
        }
    };
    let mut out = Vec::with_capacity(list.len());
    for (k, x) in list.into_iter().enumerate() {
        match x {
            Value::Object(m) => out.push((k, m)),
            _ => errs.push(bad(
                format!("{path}/{key}/{k}"),
                format!("an entry of {key} is an object"),
            )),
        }
    }
    out
}

/// One call that adds an asset with what belongs to it. It only spells out
/// the ops an agent would send one by one, so each is checked exactly as if
/// it had been: the paths it pairs with them name the field as sent.
fn add_asset(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let mut o = op.as_object().cloned().unwrap_or_default();
    o.remove("op");
    o.remove("kind");
    let mut errs = Vec::new();
    let handle = match o.remove("as") {
        None => format!("$addasset{}", path.rsplit('/').next().unwrap_or("0")),
        Some(Value::String(s)) if s.starts_with('$') => s,
        Some(_) => {
            errs.push(bad(format!("{path}/as"), "as is a handle like \"$tv\""));
            "$addasset".into()
        }
    };
    let mut fields = match o.remove("fields") {
        None => Map::new(),
        Some(Value::Object(f)) => f,
        Some(_) => {
            errs.push(bad(format!("{path}/fields"), "fields is an object"));
            Map::new()
        }
    };
    for k in ADD_RESERVED {
        let at = if fields.contains_key(*k) {
            format!("{path}/fields/{k}")
        } else if o.contains_key(*k) {
            format!("{path}/{k}")
        } else {
            continue;
        };
        errs.push(
            Problem::new(
                at,
                "not_permitted",
                format!(
                    "add_asset cannot set {k}: it adds the asset unreviewed, to be confirmed afterwards"
                ),
            )
            .fix(format!("drop {k}")),
        );
    }
    // `ids` is `external_ids` by a shorter name; both may be sent
    match o.remove("ids") {
        None => {}
        Some(Value::Object(ids)) => {
            let mut all = match fields.remove("external_ids") {
                Some(Value::Object(m)) => m,
                None => Map::new(),
                Some(_) => {
                    errs.push(bad(
                        format!("{path}/fields/external_ids"),
                        "external_ids is an object",
                    ));
                    Map::new()
                }
            };
            for (k, v) in ids {
                if all.get(&k).is_some_and(|had| *had != v) {
                    errs.push(bad(
                        format!("{path}/ids/{k}"),
                        format!("fields.external_ids already says another {k}"),
                    ));
                }
                all.insert(k, v);
            }
            fields.insert("external_ids".into(), Value::Object(all));
        }
        Some(_) => errs.push(bad(
            format!("{path}/ids"),
            "ids is an object like {\"mac\": \"...\"}",
        )),
    }
    let place = o.remove("place");
    let meters = entries(&mut o, "meters", path, &mut errs);
    let links = entries(&mut o, "links", path, &mut errs);
    let photos = match o.remove("photos") {
        None => Vec::new(),
        Some(Value::Array(l)) => l,
        Some(_) => {
            errs.push(bad(format!("{path}/photos"), "photos is a list"));
            Vec::new()
        }
    };

    // whatever else was sent goes to the create, which takes a field given
    // beside `fields` and refuses what it does not know
    let mut create = o;
    for k in ADD_RESERVED {
        create.remove(*k);
    }
    create.insert("op".into(), json!("create"));
    create.insert("kind".into(), json!(ASSET));
    create.insert("as".into(), json!(handle));
    fields.insert("confirm".into(), json!("unconfirmed"));
    create.insert("fields".into(), Value::Object(fields));
    let mut out: Vec<Value> = vec![json!(["", create])];

    for (k, mut m) in meters {
        let at = format!("/meters/{k}");
        // `at` and `note` belong to a reading: without a value they stay on
        // the meter, which refuses them
        let mut reading = Map::new();
        if m.contains_key("value") {
            for key in ["value", "at", "note"] {
                if let Some(v) = m.remove(key) {
                    reading.insert(key.into(), v);
                }
            }
        }
        let name = m.get("name").or_else(|| m.get("meter")).cloned();
        m.insert("op".into(), json!("add_meter"));
        m.insert("id".into(), json!(handle));
        out.push(json!([at, m]));
        if !reading.is_empty() {
            reading.insert("op".into(), json!("record_meter"));
            reading.insert("asset".into(), json!(handle));
            if let Some(n) = name {
                reading.insert("meter".into(), n);
            }
            out.push(json!([at, reading]));
        }
    }
    if let Some(p) = place {
        out.push(json!(["", {"op": "locate", "asset": handle, "place": p}]));
    }
    for (k, x) in photos.into_iter().enumerate() {
        let at = format!("/photos/{k}");
        let mut m = match x {
            Value::String(blob) => Map::from_iter([("blob".to_owned(), json!(blob))]),
            Value::Object(m) => m,
            _ => {
                errs.push(bad(
                    format!("{path}{at}"),
                    "a photo is a blob id from upload, or {blob, filename, caption}",
                ));
                continue;
            }
        };
        m.insert("op".into(), json!("attach"));
        m.insert("id".into(), json!(handle));
        out.push(json!([at, m]));
    }
    for (k, mut m) in links {
        // the new asset is the end the entry leaves out
        let end = match (m.contains_key("from"), m.contains_key("to")) {
            (false, true) => "from",
            (true, false) => "to",
            _ => {
                errs.push(bad(
                    format!("{path}/links/{k}"),
                    "a link names one other end, to or from; the new asset is the other",
                ));
                continue;
            }
        };
        m.insert(end.into(), json!(handle));
        m.insert("op".into(), json!("link"));
        out.push(json!([format!("/links/{k}"), m]));
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    Ok(json!({"op": flynnos_tron::plugin::EXPAND, "ops": out}))
}

/// The plugin's op specs.
pub fn specs() -> Vec<OpSpec> {
    vec![
        OpSpec {
            op: "add_asset",
            kinds: &[ASSET],
            roles: &[Role::Owner, Role::Agent],
            handler: add_asset,
        },
        OpSpec {
            op: "add_meter",
            kinds: &[ASSET],
            roles: Role::ALL,
            handler: add_meter,
        },
        OpSpec {
            op: "record_meter",
            kinds: &[READING],
            roles: Role::ALL,
            handler: record_meter,
        },
        OpSpec {
            op: "locate",
            kinds: &[READING],
            roles: &[Role::Owner, Role::Agent],
            handler: locate,
        },
        OpSpec {
            op: "record_location",
            kinds: &[READING],
            roles: Role::ALL,
            handler: record_location,
        },
        OpSpec {
            op: "assess",
            kinds: &[ASSET],
            roles: &[Role::Owner, Role::Agent],
            handler: assess,
        },
        OpSpec {
            op: "confirm",
            kinds: &[ASSET],
            roles: &[Role::Owner, Role::Agent],
            handler: confirm,
        },
        OpSpec {
            op: "ignore",
            kinds: &[ASSET],
            roles: &[Role::Owner, Role::Agent],
            handler: ignore,
        },
        OpSpec {
            op: "import_asset",
            kinds: &[ASSET],
            roles: Role::ALL,
            handler: import_asset,
        },
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn op_names_are_not_core_ops() {
        for s in super::specs() {
            assert!(!flynnos_tron::plugin::CORE_OPS.contains(&s.op), "{}", s.op);
        }
    }
}
