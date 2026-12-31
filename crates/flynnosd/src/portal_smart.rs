//! The smart filters of the Portal's Views screen (stage 5).
//!
//! [`StoreSmart`] answers `GET /api/v1/smart` and `GET /api/v1/smart/{id}`.
//! A smart filter is a named selector kept as data in `data/smart_filters.json`:
//! a `where` in the same language `find` and the bulk `plan` selector use
//! (`kinds`, `state`, `filter` with eq/in/lt/lte/gt/gte/exists/contains), plus
//! an optional `updated_days` (the `updated` filter of `find`, as a window
//! back from now). Nothing else: a filter can ask only what `find` can.
//!
//! * A date in the selector may be `{today}` or `{today+N}`, filled in with
//!   the home-zone calendar date when the filter runs.
//! * Rows are the index's own rows ([`row_in`]): the allowlist, so a smart
//!   filter shows no more than the Find index holds. People records
//!   ([`HIDDEN_KINDS`]) and voided items are never in an answer, whatever the
//!   selector says.
//! * At most [`MAX_ROWS`] rows, newest change first; `total` is the real
//!   count and `truncated` says when rows were cut.
//!
//! The data is checked when the filters are built: every selector must parse
//! against the real schema. A test builds the shipped data from the real
//! plugin set, so a bad edit fails CI; the service skips (and logs) a filter
//! the running schema cannot parse instead of refusing to start.

use crate::portal_find::mark_waiting;
use crate::portal_find::{HIDDEN_KINDS, Labels, row_in};
use flynnos_items::Schema;
use flynnos_items::model::View;
use flynnos_items::query::{State, Where};
use flynnos_items::store::ItemReader;
use flynnos_mcp::waiting::on_flynn;
use flynnos_platform::HomeZone;
use flynnos_portal_api::SmartSource;
use flynnos_tickets::kinds::is_ticket;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The filters shipped in the binary.
pub const DATA: &str = include_str!("../data/smart_filters.json");

/// The most rows one answer carries.
pub const MAX_ROWS: usize = 500;
const DAY_MS: i64 = 86_400_000;

struct Def {
    id: String,
    label: String,
    /// The `where`, with `{today}` placeholders still in it.
    spec: Value,
    updated_days: Option<i64>,
}

/// The smart filters over the store's read model.
pub struct StoreSmart<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    reader: ItemReader<S>,
    zone: HomeZone,
    defs: Vec<Def>,
}

/// Fill `{today}` and `{today+N}` in every string of `v`.
fn fill(v: &Value, now: i64, zone: &HomeZone) -> Value {
    match v {
        Value::String(s) => {
            let days = if s == "{today}" {
                Some(0)
            } else {
                s.strip_prefix("{today+")
                    .and_then(|r| r.strip_suffix('}'))
                    .and_then(|n| n.parse::<i64>().ok())
                    .filter(|n| (0..=366).contains(n))
            };
            match days {
                Some(n) => json!(zone.date(now + n * DAY_MS)),
                None => v.clone(),
            }
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| fill(x, now, zone)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), fill(x, now, zone)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn parse_defs(data: &str) -> Result<Vec<Def>, String> {
    let doc: Value =
        serde_json::from_str(data).map_err(|e| format!("smart filter data is not JSON: {e}"))?;
    let list = doc
        .get("filters")
        .and_then(Value::as_array)
        .ok_or("smart filter data needs a list \"filters\"")?;
    let mut out: Vec<Def> = Vec::new();
    for f in list {
        let text = |k: &str| {
            f.get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| format!("smart filter data: a filter needs a text \"{k}\""))
        };
        let id = text("id")?;
        if !id_ok(&id) {
            return Err(format!(
                "smart filter data: id {id} must be lower case letters, digits and dashes"
            ));
        }
        if out.iter().any(|d| d.id == id) {
            return Err(format!("smart filter data: {id} is listed twice"));
        }
        let spec = f
            .get("where")
            .filter(|w| w.is_object())
            .cloned()
            .ok_or_else(|| format!("smart filter data: {id} needs a \"where\" object"))?;
        let updated_days = match f.get("updated_days") {
            None => None,
            Some(n) => Some(
                n.as_i64()
                    .filter(|n| (1..=3650).contains(n))
                    .ok_or_else(|| format!("smart filter data: {id} updated_days is 1 to 3650"))?,
            ),
        };
        out.push(Def {
            id,
            label: text("label")?,
            spec,
            updated_days,
        });
    }
    if out.is_empty() {
        return Err("smart filter data: there must be at least one filter".into());
    }
    Ok(out)
}

fn id_ok(id: &str) -> bool {
    (1..=40).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl Def {
    /// The selector as of `now`, checked against `schema`.
    fn selector(&self, schema: &dyn Schema, now: i64, zone: &HomeZone) -> Result<Where, String> {
        Where::parse(
            schema,
            &fill(&self.spec, now, zone),
            &format!("/smart/{}", self.id),
            State::Open,
        )
        .map_err(|ps| {
            let m: Vec<String> = ps.iter().map(|p| p.message.clone()).collect();
            format!("smart filter {}: {}", self.id, m.join("; "))
        })
    }
}

const BLOCKED_ON_ME: &str = "blocked-on-me";

/// The rows a filter selects at `now`, newest change first, and the count
/// before the cut. Pure: the read model and the clock are arguments.
fn run_def(
    schema: &dyn Schema,
    v: &View,
    now: i64,
    zone: &HomeZone,
    def: &Def,
) -> Result<(Vec<flynnos_portal_api::IndexRow>, usize), String> {
    let sel = def.selector(schema, now, zone)?;
    let since = def.updated_days.map(|d| now - d * DAY_MS);
    // "Blocked on me" is the one list's tickets, not the lane's alone
    let on: BTreeSet<u64> = on_flynn(v, schema, now).into_iter().collect();
    let his = |it: &flynnos_items::model::ItemState| {
        def.id == BLOCKED_ON_ME && is_ticket(&it.kind) && on.contains(&it.id)
    };
    let mut hits: Vec<&flynnos_items::model::ItemState> = v
        .items
        .values()
        .filter(|it| !it.voided && !HIDDEN_KINDS.contains(&it.kind.as_str()))
        .filter(|it| since.is_none_or(|s| it.updated.t >= s))
        .filter(|it| sel.matches_in(Some(schema), v, it, now) || his(it))
        .collect();
    hits.sort_by(|a, b| b.updated.t.cmp(&a.updated.t).then(a.id.cmp(&b.id)));
    let total = hits.len();
    let labels = Labels::of(v, schema);
    let rows = hits
        .into_iter()
        .take(MAX_ROWS)
        .map(|it| {
            let mut row = row_in(v, schema.kind(&it.kind), &labels, it.id, it);
            mark_waiting(&mut row, &on, it.id, it);
            row
        })
        .collect();
    Ok((rows, total))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

impl<S: disc::Store> StoreSmart<S>
where
    S::Error: std::fmt::Debug,
{
    /// From the shipped data. Refuses data that does not parse against the
    /// schema (CI uses this).
    pub fn new(reader: ItemReader<S>, zone: HomeZone) -> Result<Self, String> {
        Self::from_data(reader, zone, DATA)
    }

    /// From chosen data (tests).
    pub fn from_data(reader: ItemReader<S>, zone: HomeZone, data: &str) -> Result<Self, String> {
        let defs = parse_defs(data)?;
        let now = now_ms();
        for d in &defs {
            d.selector(&**reader.schema(), now, &zone)?;
        }
        Ok(StoreSmart { reader, zone, defs })
    }

    /// For the running service: a filter the schema cannot parse is skipped
    /// and reported, the others stay.
    pub fn lenient(reader: ItemReader<S>, zone: HomeZone) -> Result<(Self, Vec<String>), String> {
        let defs = parse_defs(DATA)?;
        let now = now_ms();
        let mut skipped = Vec::new();
        let defs = defs
            .into_iter()
            .filter(|d| match d.selector(&**reader.schema(), now, &zone) {
                Ok(_) => true,
                Err(_) => {
                    skipped.push(d.id.clone());
                    false
                }
            })
            .collect();
        Ok((StoreSmart { reader, zone, defs }, skipped))
    }
}

impl<S: disc::Store + Send + Sync + 'static> SmartSource for StoreSmart<S>
where
    S::Error: std::fmt::Debug,
{
    fn list(&self) -> Value {
        json!({"filters": self.defs.iter()
            .map(|d| json!({"id": d.id, "label": d.label}))
            .collect::<Vec<_>>()})
    }

    fn run(&self, id: &str) -> Option<Value> {
        let def = self.defs.iter().find(|d| d.id == id)?;
        let schema = self.reader.schema().clone();
        let out = self
            .reader
            .read(|v, _| run_def(&*schema, v, now_ms(), &self.zone, def));
        match out {
            Ok((rows, total)) => Some(json!({
                "id": def.id,
                "label": def.label,
                "total": total,
                "truncated": total > rows.len(),
                "rows": rows,
            })),
            // a selector the schema no longer parses: as if the filter were gone
            Err(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flynnos_items::model::{ItemState, Meta};
    use flynnos_items::schema::{FieldSpec, FieldType, KindSpec, LinkType};

    struct Sch(Vec<KindSpec>);

    impl Schema for Sch {
        fn name(&self) -> &str {
            "smart-test/1"
        }
        fn kinds(&self) -> &[KindSpec] {
            &self.0
        }
        fn link_types(&self) -> &[LinkType] {
            &[]
        }
        fn summary_fields(&self) -> &[&str] {
            &[]
        }
    }

    fn text(name: &str) -> FieldSpec {
        FieldSpec::new(name, FieldType::Text { max: 200 }, false, "text")
    }

    fn kind(name: &str, prefix: &str) -> KindSpec {
        KindSpec {
            name: name.into(),
            prefix: prefix.into(),
            parent_kinds: vec![],
            fields: vec![
                text("title"),
                text("status"),
                text("due"),
                text("category"),
                text("waiting_on"),
            ],
        }
    }

    fn schema() -> Sch {
        Sch(vec![
            kind("task", "FT"),
            kind("decision", "F"),
            kind("person", "PE"),
        ])
    }

    const NOW: i64 = 1_760_000_000_000;

    /// The item number a test item is stored under, and shown as.
    fn num(prefix: &str, n: u64) -> u64 {
        flynnos_items::ids::make_id(prefix, n).unwrap()
    }

    fn shown(prefix: &str, n: u64) -> String {
        flynnos_items::ids::display(num(prefix, n))
    }

    fn item(n: u64, kind: &str, fields: Value, updated: i64) -> ItemState {
        let meta = |t| Meta {
            rc: 1,
            t,
            agent: "desk-a".into(),
            session: "s".into(),
            wv: 0,
        };
        ItemState {
            id: n,
            kind: kind.into(),
            fields: fields.as_object().unwrap().clone(),
            parent: None,
            links: Vec::new(),
            closed: None,
            voided: false,
            version: 1,
            created: meta(1),
            updated: meta(updated),
            history: Vec::new(),
        }
    }

    fn def(id: &str) -> Def {
        parse_defs(DATA)
            .unwrap()
            .into_iter()
            .find(|d| d.id == id)
            .unwrap()
    }

    fn ids(view: &View, id: &str) -> Vec<String> {
        let (rows, _) = run_def(&schema(), view, NOW, &HomeZone::default(), &def(id)).unwrap();
        rows.into_iter().map(|r| r.id).collect()
    }

    /// The home-zone date `n` days from NOW.
    fn day(n: i64) -> String {
        HomeZone::default().date(NOW + n * DAY_MS)
    }

    fn sample() -> View {
        let mut v = View::default();
        let mut put = |n: u64, kind: &str, fields: Value, updated: i64| {
            let id = num(if kind == "decision" { "F" } else { "FT" }, n);
            v.items.insert(id, item(id, kind, fields, updated));
        };
        put(
            1,
            "task",
            json!({"title": "Synthetic due soon", "due": day(2)}),
            NOW - 5,
        );
        put(
            2,
            "task",
            json!({"title": "Synthetic due next month", "due": day(30)}),
            NOW - 4,
        );
        put(
            3,
            "task",
            json!({"title": "Synthetic overdue", "due": day(-3)}),
            NOW - 3,
        );
        put(
            4,
            "task",
            json!({"title": "Synthetic truck job", "category": "vehicles"}),
            NOW - 2,
        );
        put(
            5,
            "task",
            json!({"title": "Synthetic kitchen job", "category": "home"}),
            NOW - 1,
        );
        put(
            6,
            "decision",
            json!({"title": "Synthetic fresh decision"}),
            NOW - DAY_MS,
        );
        put(
            7,
            "decision",
            json!({"title": "Synthetic old decision"}),
            NOW - 40 * DAY_MS,
        );
        put(
            8,
            "task",
            json!({"title": "Synthetic waits on owner", "waiting_on": "owner"}),
            NOW - 6,
        );
        v
    }

    #[test]
    fn due_this_week_is_today_through_six_days_on() {
        let v = sample();
        let got = ids(&v, "due-this-week");
        assert_eq!(got, vec![shown("FT", 1)]);
    }

    #[test]
    fn shop_and_fleet_is_a_category_filter() {
        let got = ids(&sample(), "shop-and-fleet");
        assert_eq!(got, vec![shown("FT", 4)]);
    }

    #[test]
    fn recent_decisions_are_decisions_changed_in_the_window() {
        let got = ids(&sample(), "recent-decisions");
        assert_eq!(got, vec![shown("F", 6)]);
    }

    /// FT-1677: "Blocked on me" is everything that waits on Flynn, by the one
    /// rule the "Needs you" lane and Notifications use (the tickets' own
    /// `needs_flynn` lane), with or without a blocker.
    #[test]
    fn blocked_on_me_is_the_needs_you_set_blocker_or_not() {
        let plugins = flynnos_mcp::default_plugins(&HomeZone::default()).expect("plugins load");
        let schema = plugins.schema().clone();
        let mut v = View::default();
        let mut put = |n: u64, kind: &str, fields: Value| {
            let id = num("FT", n);
            v.items.insert(id, item(id, kind, fields, NOW - n as i64));
        };
        put(
            1,
            "task",
            json!({"subject": "Synthetic pick", "status": "todo", "waiting_on": "owner"}),
        );
        put(
            2,
            "task",
            json!({"subject": "Synthetic note form", "status": "waiting",
                   "waiting_on": "Flynn - three picks"}),
        );
        put(
            3,
            "question",
            json!({"subject": "Synthetic ask", "status": "asked"}),
        );
        put(
            4,
            "task",
            json!({"subject": "Synthetic not his", "status": "todo", "waiting_on": "parts"}),
        );
        let (rows, total) = run_def(
            &*schema,
            &v,
            NOW,
            &HomeZone::default(),
            &def("blocked-on-me"),
        )
        .unwrap();
        let got: Vec<String> = rows.into_iter().map(|r| r.id).collect();
        assert_eq!(got, [shown("FT", 1), shown("FT", 2), shown("FT", 3)]);
        // the same set and count Notifications lists
        let brief = schema.brief(&v, NOW, 50, None);
        assert_eq!(brief["needs_flynn_total"], json!(total));
        let mut listed: Vec<String> = brief["needs_flynn"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect();
        listed.sort();
        assert_eq!(listed, got);
    }

    #[test]
    fn people_and_voided_items_never_appear() {
        let mut v = sample();
        v.items.insert(
            num("PE", 9),
            item(
                num("PE", 9),
                "person",
                json!({"title": "Synthetic Person", "category": "vehicles"}),
                NOW,
            ),
        );
        let mut gone = item(
            num("FT", 10),
            "task",
            json!({"title": "Synthetic voided", "category": "vehicles"}),
            NOW,
        );
        gone.voided = true;
        v.items.insert(num("FT", 10), gone);
        assert_eq!(ids(&v, "shop-and-fleet").len(), 1);
    }

    #[test]
    fn rows_are_newest_first_and_cut_with_the_real_count() {
        let mut v = View::default();
        for n in 1..=(MAX_ROWS as u64 + 5) {
            let id = num("FT", n);
            v.items.insert(
                id,
                item(
                    id,
                    "task",
                    json!({"title": "Synthetic", "category": "saw"}),
                    NOW + n as i64,
                ),
            );
        }
        let (rows, total) = run_def(
            &schema(),
            &v,
            NOW,
            &HomeZone::default(),
            &def("shop-and-fleet"),
        )
        .unwrap();
        assert_eq!(rows.len(), MAX_ROWS);
        assert_eq!(total, MAX_ROWS + 5);
        assert!(rows[0].updated > rows[1].updated);
    }

    #[test]
    fn placeholders_are_filled_and_other_text_is_left_alone() {
        let z = HomeZone::default();
        let v = json!({"a": "{today}", "b": ["{today+2}", "{today+x}", "keep"]});
        let f = fill(&v, NOW, &z);
        assert_eq!(f["a"], json!(z.date(NOW)));
        assert_eq!(f["b"][0], json!(z.date(NOW + 2 * DAY_MS)));
        assert_eq!(f["b"][1], "{today+x}");
        assert_eq!(f["b"][2], "keep");
    }

    #[test]
    fn bad_data_is_refused() {
        for bad in [
            "not json",
            r#"{"filters": []}"#,
            r#"{"filters": [{"id": "Bad Id", "label": "x", "where": {}}]}"#,
            r#"{"filters": [{"id": "a", "label": "x"}]}"#,
            r#"{"filters": [{"id": "a", "label": "x", "where": {}, "updated_days": 0}]}"#,
            r#"{"filters": [{"id": "a", "label": "x", "where": {}}, {"id": "a", "label": "y", "where": {}}]}"#,
        ] {
            assert!(parse_defs(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_shipped_data_parses_against_the_real_schema() {
        let plugins = flynnos_mcp::default_plugins(&HomeZone::default()).expect("plugins load");
        let schema = plugins.schema().clone();
        let defs = parse_defs(DATA).expect("shipped data is valid");
        assert_eq!(
            defs.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(),
            [
                "blocked-on-me",
                "due-this-week",
                "recent-decisions",
                "shop-and-fleet"
            ]
        );
        for d in &defs {
            d.selector(&*schema, NOW, &HomeZone::default())
                .unwrap_or_else(|e| panic!("{e}"));
        }
    }
}
