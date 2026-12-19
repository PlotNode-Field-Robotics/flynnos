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
//!   before, `update` of its `import.seen_at` (no duplicate).

use crate::computed::{meter_defs, ref_id, text, when_text};
use crate::kinds::{
    ASSET, ASSET_PREFIX, LOCATION_METER, METER_KINDS, PLACE, PLACE_PREFIX, READING, READING_PREFIX,
    UNITS,
};
use flynnos_items::ids::display;
use flynnos_items::model::ItemState;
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
/// named by its `$handle` (FT-959).
enum Named<'v> {
    Live(&'v ItemState),
    New { defs: Vec<Value> },
}

impl Named<'_> {
    fn live(&self) -> Option<&ItemState> {
        match self {
            Named::Live(a) => Some(a),
            Named::New { .. } => None,
        }
    }

    fn def_values(&self) -> Vec<Value> {
        match self {
            Named::Live(a) => a
                .fields
                .get("meter_defs")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            Named::New { defs } => defs.clone(),
        }
    }

    /// meter name -> (unit, kind)
    fn defs(&self) -> std::collections::BTreeMap<String, (String, String)> {
        match self {
            Named::Live(a) => meter_defs(a),
            Named::New { defs } => defs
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
                .collect(),
        }
    }
}

/// The meters of the item `$handle` names, as the batch's earlier ops leave
/// them: its create's `meter_defs`, then the last update that set them.
fn pending(ctx: &OpCtx<'_>, s: &str, kind: &str) -> Option<Vec<Value>> {
    if !s.starts_with('$') {
        return None;
    }
    let is = |o: &Value, name: &str| o.get("op").and_then(Value::as_str) == Some(name);
    let c = ctx.done.iter().find(|o| {
        is(o, "create")
            && o.get("as").and_then(Value::as_str) == Some(s)
            && o.get("kind").and_then(Value::as_str) == Some(kind)
    })?;
    let list = |v: Option<&Value>| v.and_then(Value::as_array).cloned();
    let mut defs = list(c.get("fields").and_then(|f| f.get("meter_defs"))).unwrap_or_default();
    for o in ctx.done {
        if is(o, "update")
            && o.get("id").and_then(Value::as_str) == Some(s)
            && let Some(d) = list(o.get("set").and_then(|f| f.get("meter_defs")))
        {
            defs = d;
        }
    }
    Some(defs)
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
            .map(|defs| Named::New { defs })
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
    live(ctx, s, prefix, kind, at).map(Named::Live)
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
    let op = &alias_asset(op, true);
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
    let mut defs = a.def_values();
    defs.push(json!({"name": name, "unit": unit, "kind": kind}));
    Ok(match a {
        Named::Live(a) => update(&o, a, json!({"meter_defs": defs})),
        // an item this batch creates has no version yet
        Named::New { .. } => json!({"op": "update", "id": id, "set": {"meter_defs": defs}}),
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

fn record_meter(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let o = alias_to_asset(op, true)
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
        && let Some(a) = a.live()
        && let Some(new) = v.as_f64()
    {
        let off = crate::computed::utc();
        let new_at = o
            .get("at")
            .and_then(Value::as_str)
            .and_then(|s| crate::computed::when_ms_in(s, &off))
            .unwrap_or(ctx.now);
        if let Some(last) = crate::computed::latest(ctx.view, a.id, meter, &off)
            && let Some(old) = last.fields.get("value").and_then(Value::as_f64)
            && new < old
            && new_at >= crate::computed::reading_at(last, &off)
        {
            return Err(vec![
                Problem::new(
                    format!("{path}/value"),
                    "invalid_argument",
                    format!(
                        "{asset} {meter} is a counter: it goes from {old} ({}) down to {new}, and a counter only goes up",
                        display(last.id)
                    ),
                )
                .fix(format!(
                    "if the counter was reset, send reset: true; if {} was wrong, send corrects: \"{}\"",
                    display(last.id),
                    display(last.id)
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
    let o = alias_to_asset(op, false)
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
    let o = alias_to_asset(op, false)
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
    let op = &alias_asset(op, false);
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
    let op = &alias_asset(op, false);
    let o = op.as_object().cloned().unwrap_or_default();
    let errs = only_keys(&o, &["op", "kind", "id", "expected_version"], ctx.path);
    if !errs.is_empty() {
        return Err(errs);
    }
    let a = asset_of(ctx, &o)?;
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
const IMPORT_RESERVED: &[&str] = &["confirm", "review", "import"];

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

/// The plugin's op specs.
pub fn specs() -> Vec<OpSpec> {
    vec![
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
