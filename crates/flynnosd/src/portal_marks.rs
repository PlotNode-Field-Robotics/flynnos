//! Flynn's marks for the Portal (FT-715): the daemon's side of
//! `GET /api/v1/marks`.
//!
//! A mark is a highlight, a note or a favourite on a GEM page, kept apart from
//! the page. This reads the live ones from the item store's read model, newest
//! first, at most [`MAX_MARKS`]. A row has `id`, `v` (what an update sends back
//! as `expected_version`), `target`, `style`, `quote`, `before`, `after`,
//! `section`, `note` (null when not set), and `created_ms` and `updated_ms`.
//! They are Flynn's own words and are sent as he wrote them, to his own
//! signed-in session only. They are in no other list: the browser index, the
//! home page, search, counts and Recent changes all leave them out.

use flynnos_items::ids::display;
use flynnos_items::model::ItemState;
use flynnos_items::store::ItemReader;
use flynnos_portal_api::{MAX_MARKS, MarkQuery, MarkSource};
use serde_json::{Value, json};

/// The marks over the store's read model.
pub struct StoreMarks<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    reader: ItemReader<S>,
}

impl<S: disc::Store> StoreMarks<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(reader: ItemReader<S>) -> Self {
        StoreMarks { reader }
    }
}

impl<S: disc::Store + Send + Sync + 'static> MarkSource for StoreMarks<S>
where
    S::Error: std::fmt::Debug,
{
    fn list(&self, q: &MarkQuery) -> Value {
        self.reader.read(|v, _| {
            let mut live = flynnos_records::marks(v, q.target.as_deref());
            let marks: Vec<Value> = live.by_ref().take(MAX_MARKS).map(row_of).collect();
            json!({"count": marks.len(), "marks": marks, "truncated": live.next().is_some()})
        })
    }
}

fn row_of(it: &ItemState) -> Value {
    let text = |f: &str| it.fields.get(f).and_then(Value::as_str);
    json!({
        "id": display(it.id),
        "v": flynnos_items::engine::version_token(it.version),
        "target": text("target"),
        "style": text("style"),
        "quote": text("quote"),
        "before": text("before"),
        "after": text("after"),
        "section": text("section"),
        "note": text("note"),
        "created_ms": it.created.t,
        "updated_ms": it.updated.t,
    })
}
