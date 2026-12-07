//! Saved views (GH #54, #255), kept on this Mac.
//!
//! The service has no saved-view ops yet (spec 8.1/8.5 describe `VW-n` items
//! and `find {view}`), so PORTAL keeps the owner's views in
//! `saved-views.json` beside `flynnos.toml`, read and written whole. They
//! follow the Mac, not the box, like the GEM favourites. When the server grows
//! the ops, `McpTickets` can send them there and this file becomes the
//! fallback. Views have ids `VW-n` and the same `Query` the built-ins use.

use flynnos_ui_core::tickets::{Cmp, Query, SavedView, SortKey, StateFilter, Term};
use serde_json::{Value, json};
use std::path::PathBuf;

pub const FILE: &str = "saved-views.json";
/// The most views kept, and the longest name.
const MAX_VIEWS: usize = 200;
const MAX_NAME: usize = 80;
const MAX_BYTES: u64 = 512 * 1024;

/// The file's place: `$FLYNNOS_VIEWS`, else beside `flynnos.toml`.
pub fn default_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("FLYNNOS_VIEWS").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    Some(crate::config::default_path()?.parent()?.join(FILE))
}

pub struct ViewStore {
    path: Option<PathBuf>,
    views: Vec<SavedView>,
    next: u32,
}

impl ViewStore {
    pub fn open(path: Option<PathBuf>) -> ViewStore {
        let mut s = ViewStore {
            path,
            views: Vec::new(),
            next: 1,
        };
        s.reload();
        s
    }

    /// Reads the file again (another PORTAL may have written it).
    pub fn reload(&mut self) {
        let Some(p) = &self.path else { return };
        use std::io::Read;
        let mut text = String::new();
        let Ok(f) = std::fs::File::open(p) else {
            return;
        };
        let _ = f.take(MAX_BYTES).read_to_string(&mut text);
        let Ok(v) = serde_json::from_str::<Value>(&text) else {
            return;
        };
        self.views = v["views"]
            .as_array()
            .map(|a| a.iter().take(MAX_VIEWS).filter_map(view_of).collect())
            .unwrap_or_default();
        let top = self
            .views
            .iter()
            .filter_map(|v| v.id.strip_prefix("VW-")?.parse::<u32>().ok())
            .max()
            .unwrap_or(0);
        self.next = top + 1;
    }

    pub fn list(&self) -> &[SavedView] {
        &self.views
    }

    fn write(&self) -> Result<(), String> {
        let Some(p) = &self.path else {
            // no config folder: the views live for this session only
            return Ok(());
        };
        let dir = p.parent().ok_or("no config folder to keep views in")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let body = json!({"views": self.views.iter().map(json_of).collect::<Vec<_>>()});
        let tmp = p.with_extension(format!("tmp{}", std::process::id()));
        std::fs::write(
            &tmp,
            serde_json::to_string_pretty(&body).unwrap_or_default() + "\n",
        )
        .map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, p).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })
    }

    /// The version of the view called `name`, if there is one.
    pub fn version_of_name(&self, name: &str) -> Option<u32> {
        let name = name.trim();
        self.views.iter().find(|v| v.name == name).map(|v| v.v)
    }

    pub fn find(&self, id: &str) -> Option<&SavedView> {
        self.views.iter().find(|v| v.id == id)
    }

    /// Applies all the ops or none: they are checked and made on a copy, and
    /// the file is written once. `expect` is the version each view had when
    /// the plan was made; a view changed since then is refused as stale.
    /// Returns what each op did, for the receipt.
    pub fn apply(&mut self, ops: &[ViewOp]) -> Result<Vec<Done>, String> {
        self.reload();
        let (views, next) = (self.views.clone(), self.next);
        let r = self.apply_mem(ops);
        if r.is_err() {
            self.views = views;
            self.next = next;
            return r;
        }
        if let Err(e) = self.write() {
            self.views = views;
            self.next = next;
            return Err(e);
        }
        r
    }

    fn apply_mem(&mut self, ops: &[ViewOp]) -> Result<Vec<Done>, String> {
        let mut done = Vec::new();
        for op in ops {
            match op {
                ViewOp::Save {
                    name,
                    query,
                    shared,
                    expect,
                } => {
                    let name: String = name.trim().chars().take(MAX_NAME).collect();
                    if name.is_empty() {
                        return Err("type a name for the view first".into());
                    }
                    if self.version_of_name(&name) != *expect {
                        return Err(format!(
                            "conflict: view {name} changed since the plan; try again"
                        ));
                    }
                    let mut query = query.clone();
                    query.cursor = None;
                    let id = match self.views.iter().position(|v| v.name == name) {
                        Some(i) => {
                            let v = &mut self.views[i];
                            v.query = query;
                            v.shared = *shared;
                            v.v += 1;
                            v.id.clone()
                        }
                        None => {
                            if self.views.len() >= MAX_VIEWS {
                                return Err(format!(
                                    "{MAX_VIEWS} saved views is the most; delete one first"
                                ));
                            }
                            let id = format!("VW-{}", self.next);
                            self.next += 1;
                            self.views.push(SavedView {
                                id: id.clone(),
                                name: name.clone(),
                                query,
                                builtin: false,
                                shared: *shared,
                                v: 1,
                            });
                            id
                        }
                    };
                    done.push(Done::Saved { id, name });
                }
                ViewOp::Delete { id, expect } => {
                    let i = self
                        .views
                        .iter()
                        .position(|v| &v.id == id)
                        .ok_or_else(|| format!("{id} is already gone"))?;
                    if self.views[i].v != *expect {
                        return Err(format!(
                            "conflict: view {id} changed since you read it; read it again"
                        ));
                    }
                    let name = self.views.remove(i).name;
                    done.push(Done::Deleted { name });
                }
            }
        }
        Ok(done)
    }

    /// Saves one view (a plan of one op).
    pub fn save(&mut self, name: &str, query: &Query, shared: bool) -> Result<String, String> {
        self.reload();
        let expect = self.version_of_name(name);
        let done = self.apply(&[ViewOp::Save {
            name: name.into(),
            query: query.clone(),
            shared,
            expect,
        }])?;
        match done.into_iter().next() {
            Some(Done::Saved { id, .. }) => Ok(id),
            _ => Err("nothing saved".into()),
        }
    }

    /// Deletes one view whatever its version.
    pub fn delete(&mut self, id: &str) -> Result<String, String> {
        self.reload();
        let expect = self.find(id).map_or(0, |v| v.v);
        let done = self.apply(&[ViewOp::Delete {
            id: id.into(),
            expect,
        }])?;
        match done.into_iter().next() {
            Some(Done::Deleted { name }) => Ok(name),
            _ => Err("nothing deleted".into()),
        }
    }
}

/// One change to the views, with the version it was planned against.
#[derive(Clone, Debug)]
pub enum ViewOp {
    Save {
        name: String,
        query: Query,
        shared: bool,
        /// The version of the view of that name when planned (`None`: none).
        expect: Option<u32>,
    },
    Delete {
        id: String,
        expect: u32,
    },
}

/// What a [`ViewOp`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Done {
    Saved { id: String, name: String },
    Deleted { name: String },
}

fn json_of(v: &SavedView) -> Value {
    let q = &v.query;
    json!({
        "id": v.id, "name": v.name, "shared": v.shared, "v": v.v,
        "state": match q.state { StateFilter::Open => "open", StateFilter::Closed => "closed", StateFilter::Any => "any" },
        "terms": q.terms.iter().map(|t| json!({"field": t.field, "cmp": match t.cmp {
            Cmp::Eq => "eq", Cmp::Not => "not", Cmp::Lt => "lt", Cmp::Gt => "gt", Cmp::Has => "has" },
            "value": t.value})).collect::<Vec<_>>(),
        "text": q.text,
        "order": q.order.iter().map(|o| json!({"field": o.field, "desc": o.desc})).collect::<Vec<_>>(),
        "group_by": q.group_by,
    })
}

fn view_of(v: &Value) -> Option<SavedView> {
    let id = v["id"].as_str()?.to_string();
    id.strip_prefix("VW-")?.parse::<u32>().ok()?;
    let name: String = crate::text::clean(v["name"].as_str()?)
        .chars()
        .take(MAX_NAME)
        .collect();
    let state = match v["state"].as_str() {
        Some("closed") => StateFilter::Closed,
        Some("any") => StateFilter::Any,
        _ => StateFilter::Open,
    };
    let terms: Vec<Term> = v["terms"]
        .as_array()?
        .iter()
        .take(50)
        .filter_map(|t| {
            Some(Term {
                field: crate::text::clean(t["field"].as_str()?),
                cmp: match t["cmp"].as_str()? {
                    "eq" => Cmp::Eq,
                    "not" => Cmp::Not,
                    "lt" => Cmp::Lt,
                    "gt" => Cmp::Gt,
                    "has" => Cmp::Has,
                    _ => return None,
                },
                value: crate::text::clean(t["value"].as_str().unwrap_or("")),
            })
        })
        .collect();
    let text = crate::text::clean(v["text"].as_str().unwrap_or(""));
    let order: Vec<SortKey> = v["order"]
        .as_array()
        .map(|a| {
            a.iter()
                .take(5)
                .filter_map(|o| {
                    Some(SortKey {
                        field: crate::text::clean(o["field"].as_str()?),
                        desc: o["desc"].as_bool().unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let mut q = Query {
        state,
        terms,
        text,
        group_by: v["group_by"].as_str().map(crate::text::clean),
        ..Query::default()
    };
    if !order.is_empty() {
        q.order = order;
    }
    Some(SavedView {
        id,
        name,
        query: q,
        builtin: false,
        shared: v["shared"].as_bool().unwrap_or(false),
        v: u32::try_from(v["v"].as_u64().unwrap_or(1)).unwrap_or(1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("portal-views-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join(FILE)
    }

    fn q() -> Query {
        let mut q = Query::default();
        q.terms.push(Term {
            field: "priority".into(),
            cmp: Cmp::Has,
            value: "high".into(),
        });
        q.group_by = Some("kind".into());
        q
    }

    #[test]
    fn views_round_trip_through_the_file() {
        let p = tmp("rt");
        let mut s = ViewStore::open(Some(p.clone()));
        assert!(s.list().is_empty());
        assert_eq!(s.save("urgent stuff", &q(), false).unwrap(), "VW-1");
        assert_eq!(s.save("second", &q(), false).unwrap(), "VW-2");
        let s2 = ViewStore::open(Some(p.clone()));
        assert_eq!(s2.list().len(), 2);
        assert_eq!(s2.list()[0].query, {
            let mut e = q();
            e.cursor = None;
            e
        });
        assert_eq!(s2.list()[0].name, "urgent stuff");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn a_name_is_replaced_and_ids_are_never_reused() {
        let p = tmp("re");
        let mut s = ViewStore::open(Some(p.clone()));
        s.save("a", &q(), false).unwrap();
        s.save("b", &q(), false).unwrap();
        assert_eq!(s.save("a", &Query::default(), false).unwrap(), "VW-1");
        assert_eq!(s.list().len(), 2);
        assert_eq!(s.list()[0].v, 2);
        assert_eq!(s.delete("VW-2").unwrap(), "b");
        assert_eq!(
            s.save("c", &q(), false).unwrap(),
            "VW-2",
            "ids follow the highest left"
        );
        assert!(s.delete("VW-9").is_err());
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn a_batch_is_all_or_nothing_and_stale_versions_are_refused() {
        let p = tmp("batch");
        let mut s = ViewStore::open(Some(p.clone()));
        s.save("keep", &q(), false).unwrap();
        // the second op fails (gone): the first must not stick
        let r = s.apply(&[
            ViewOp::Save {
                name: "new".into(),
                query: q(),
                shared: false,
                expect: None,
            },
            ViewOp::Delete {
                id: "VW-9".into(),
                expect: 1,
            },
        ]);
        assert!(r.is_err());
        assert_eq!(s.list().len(), 1);
        assert_eq!(ViewStore::open(Some(p.clone())).list().len(), 1);
        // a delete planned at version 1 is stale once the view was replaced
        s.save("keep", &Query::default(), false).unwrap();
        let r = s.apply(&[ViewOp::Delete {
            id: "VW-1".into(),
            expect: 1,
        }]);
        assert!(r.unwrap_err().contains("conflict"));
        // a save planned when no such view existed is stale once it does
        let r = s.apply(&[ViewOp::Save {
            name: "keep".into(),
            query: q(),
            shared: false,
            expect: None,
        }]);
        assert!(r.unwrap_err().contains("conflict"));
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn a_blank_name_and_a_junk_file_are_safe() {
        let p = tmp("junk");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "not json").unwrap();
        let mut s = ViewStore::open(Some(p.clone()));
        assert!(s.list().is_empty());
        assert!(s.save("  ", &q(), false).is_err());
        assert!(s.save("ok", &q(), false).is_ok());
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn without_a_folder_views_last_the_session() {
        let mut s = ViewStore::open(None);
        s.save("x", &q(), false).unwrap();
        assert_eq!(s.list().len(), 1);
    }
}
