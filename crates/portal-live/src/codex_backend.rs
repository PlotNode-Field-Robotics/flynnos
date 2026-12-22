//! The Codex view's data over MCP: [`McpCodex`] implements
//! [`flynnos_ui_core::codex::CodexBackend`] with `get @codex...` for reads and
//! `apply` for writes (one op per change; a new article and its files go in
//! one atomic `apply`). The link is made on first use. Reads and writes are
//! short calls; a slow ARCADE shows as a status line, never a hang (every call
//! has a timeout).

use crate::client::{LinkError, McpClient};
use crate::config::CommandSpec;
use crate::text::{clean, clean_multiline};
use flynnos_ui_core::codex::{
    Article, Brief, Claim, CodexBackend, CodexError, Draft, FileRef, HistoryRow, Hit, Landing,
    LinkRef, Mark, Related, backend::Result,
};
use flynnos_ui_core::viewer::{Picture, ViewDoc, ViewSource};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;

const CONNECT: Duration = Duration::from_secs(20);
const CALL: Duration = Duration::from_secs(20);

pub struct McpCodex {
    spec: Option<CommandSpec>,
    client: Option<McpClient>,
    seq: u64,
    /// The shared viewer's reads and saves (`get @view`, `revise`) are the
    /// ones tickets use, on a link of their own.
    view: Option<crate::tickets_backend::McpTickets>,
    /// The long texts of each article as last read, so a save does not send
    /// back one the editor left alone.
    read: HashMap<String, LongText>,
}

/// `why`, `body` and `notes` of one version of an article, as read.
struct LongText {
    version: u32,
    why: String,
    body: String,
    notes: String,
}

impl McpCodex {
    pub fn new(spec: Option<CommandSpec>) -> McpCodex {
        McpCodex {
            view: spec.clone().map(crate::tickets_backend::McpTickets::new),
            spec,
            client: None,
            seq: 0,
            read: HashMap::new(),
        }
    }

    fn call(&mut self, tool: &str, args: Value) -> Result<Value> {
        if self.client.is_none() {
            let spec = self.spec.as_ref().ok_or_else(|| {
                CodexError::new("no_link", "no [connectors.arcade] in flynnos.toml")
            })?;
            self.client = Some(McpClient::connect(spec, CONNECT).map_err(link)?);
        }
        let c = self.client.as_mut().expect("just connected");
        match c.call(tool, args, CALL) {
            Ok(v) => Ok(v),
            Err(e) => {
                if !matches!(e, LinkError::Tool(..)) {
                    // the link is gone: the next call connects again
                    self.client = None;
                }
                Err(link(e))
            }
        }
    }

    fn get(&mut self, id: &str) -> Result<Value> {
        let r = self.call("get", json!({"ids": [id], "view": "full"}))?;
        let it = r["items"][0].clone();
        if it.is_null() {
            return Err(CodexError::new(
                "not_found",
                format!("{id} is not in the Codex"),
            ));
        }
        // a Codex read that names no article says why (FT-608)
        if let Some(why) = it["fields"]["error"].as_str() {
            return Err(CodexError::new("not_found", why.to_owned()));
        }
        Ok(it)
    }

    fn key(&mut self, what: &str) -> String {
        self.seq += 1;
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        format!("portal-codex-{what}-{t}-{}", self.seq)
    }

    /// `plan`, then `apply` the plan: an inline `apply` of ops takes only
    /// quick captures (it refuses an article create as `not_supported`).
    fn apply(&mut self, what: &str, ops: Vec<Value>) -> Result<Value> {
        let plan = self.call("plan", json!({"ops": ops}))?;
        let Some(id) = plan["plan_id"].as_str().map(str::to_owned) else {
            return Err(CodexError::new("unexpected", "the server made no plan"));
        };
        let key = self.key(what);
        self.call("apply", json!({"plan_id": id, "idempotency_key": key}))
    }
}

impl McpCodex {
    fn viewer(&mut self) -> std::result::Result<&mut crate::tickets_backend::McpTickets, String> {
        self.view
            .as_mut()
            .ok_or_else(|| "no [connectors.arcade] in flynnos.toml".to_string())
    }
}

/// The shared viewer over the same MCP calls tickets use: `get @view/...`,
/// `resources/read flynn://view/...`, and a save as `upload` + `revise`.
impl ViewSource for McpCodex {
    fn view_open(&mut self, blob: &str) -> std::result::Result<ViewDoc, String> {
        self.viewer()?.view_open(blob)
    }
    fn view_page(
        &mut self,
        blob: &str,
        page: u32,
        width: u32,
    ) -> std::result::Result<Picture, String> {
        self.viewer()?.view_page(blob, page, width)
    }
    fn view_texts(&mut self, blob: &str) -> std::result::Result<Vec<String>, String> {
        self.viewer()?.view_texts(blob)
    }
    fn view_save(
        &mut self,
        lk: &str,
        from: &str,
        filename: &str,
        text: &str,
        key: &str,
    ) -> std::result::Result<(String, String), String> {
        self.viewer()?.view_save(lk, from, filename, text, key)
    }
    fn view_comment(
        &mut self,
        owner: &str,
        text: &str,
        key: &str,
    ) -> std::result::Result<(), String> {
        self.viewer()?.view_comment(owner, text, key)
    }
}

fn link(e: LinkError) -> CodexError {
    match e {
        LinkError::Tool(code, msg) => CodexError::new(&code, msg),
        other => CodexError::new("no_link", other.to_string()),
    }
}

fn s(v: &Value) -> String {
    v.as_str().map(clean).unwrap_or_default()
}

/// [`s`] for a text of many lines.
fn long(v: &Value) -> String {
    v.as_str().map(clean_multiline).unwrap_or_default()
}

/// A history row's reasons: the `reasons` list, or an older singular `reason`.
fn reason_text(r: &Value) -> String {
    let mut rs = strings(&r["reasons"]);
    let one = s(&r["reason"]);
    if !one.is_empty() {
        rs.push(one);
    }
    rs.join("; ")
}

fn version(v: &Value) -> u32 {
    match v {
        Value::Number(n) => n.as_u64().unwrap_or(0) as u32,
        Value::String(t) => t.trim_start_matches("v:").parse().unwrap_or(0),
        _ => 0,
    }
}

fn brief(v: &Value, note: String) -> Brief {
    Brief {
        id: s(&v["id"]),
        title: s(&v["title"]),
        note,
    }
}

fn briefs(v: &Value, note: impl Fn(&Value) -> String) -> Vec<Brief> {
    v.as_array()
        .map(|a| a.iter().map(|b| brief(b, note(b))).collect())
        .unwrap_or_default()
}

/// `{model, hw_rev, firmware}` as `EG4 6000XP · hw rev B · fw 3.2-3.4`.
pub fn applies_text(a: &Value) -> String {
    let mut p = Vec::new();
    if let Some(m) = a["model"].as_str().filter(|x| !x.is_empty()) {
        p.push(clean(m));
    }
    if let Some(m) = a["hw_rev"].as_str().filter(|x| !x.is_empty()) {
        p.push(format!("hw rev {}", clean(m)));
    }
    if let Some(m) = a["firmware"].as_str().filter(|x| !x.is_empty()) {
        p.push(format!("fw {}", clean(m)));
    }
    p.join(" · ")
}

/// The reverse of [`applies_text`]; words that are none of the three parts
/// are taken as the model.
pub fn applies_obj(t: &str) -> Value {
    let (mut model, mut hw, mut fw) = (Vec::new(), String::new(), String::new());
    for part in t.split('·').map(str::trim).filter(|p| !p.is_empty()) {
        if let Some(r) = part
            .strip_prefix("hw rev ")
            .or_else(|| part.strip_prefix("hw "))
        {
            hw = r.trim().to_owned();
        } else if let Some(r) = part.strip_prefix("fw ") {
            fw = r.trim().to_owned();
        } else {
            model.push(part.to_owned());
        }
    }
    let mut o = serde_json::Map::new();
    if !model.is_empty() {
        o.insert("model".into(), json!(model.join(" ")));
    }
    if !hw.is_empty() {
        o.insert("hw_rev".into(), json!(hw));
    }
    if !fw.is_empty() {
        o.insert("firmware".into(), json!(fw));
    }
    Value::Object(o)
}

fn claim_of(c: &Value) -> Claim {
    Claim {
        mark: c["mark"]
            .as_str()
            .and_then(Mark::parse)
            .unwrap_or(Mark::SourceSays),
        text: s(&c["text"]),
        applies: applies_text(&c["applies"]),
        source: s(&c["source"]),
    }
}

fn claim_json(c: &Claim) -> Value {
    let mut j = json!({"text": c.text, "mark": c.mark.word()});
    if !c.applies.is_empty() {
        j["applies"] = applies_obj(&c.applies);
    }
    if !c.source.is_empty() {
        j["source"] = json!(c.source);
    }
    j
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(clean)).collect())
        .unwrap_or_default()
}

/// `2m`, `3h`, `5d` since a time in seconds or milliseconds.
fn ago_secs(t: i64) -> String {
    let t = if t > 100_000_000_000 { t / 1000 } else { t };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let d = (now - t).max(0);
    match d {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m", d / 60),
        3600..=86399 => format!("{}h", d / 3600),
        _ => format!("{}d", d / 86400),
    }
}

fn ago(t: &Value) -> String {
    t.as_i64().map(ago_secs).unwrap_or_default()
}

impl CodexBackend for McpCodex {
    fn landing(&mut self) -> Result<Landing> {
        let it = self.get("@codex")?;
        let f = &it["fields"];
        let used = |b: &Value| format!("{}×", b["touches"].as_u64().unwrap_or(0));
        let recent = |b: &Value| format!("{} · {}", ago(&b["at"]), s(&b["by"]));
        Ok(Landing {
            count: f["count"].as_u64().unwrap_or(0) as usize,
            claims: f["claims"].as_u64().unwrap_or(0) as usize,
            files: f["files"].as_u64().unwrap_or(0) as usize,
            pinned: briefs(&f["pinned"], |_| String::new()),
            favorites: briefs(&f["favorites"], |_| String::new()),
            recent: briefs(&f["recent"], recent),
            most_used: briefs(&f["most_used"], used),
            index: f["index"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|r| (s(&r["area"]), r["n"].as_u64().unwrap_or(0) as usize))
                        .collect()
                })
                .unwrap_or_default(),
            disputed: f["needs"]["disputed"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|d| (s(&d["id"]), s(&d["title"]), s(&d["text"])))
                        .collect()
                })
                .unwrap_or_default(),
            waiting_files: f["needs"]["waiting_count"].as_u64().unwrap_or(0) as usize,
        })
    }

    fn search(&mut self, query: &str) -> Result<Vec<Hit>> {
        let it = self.get(&format!("@codex/search/{}", clean(query)))?;
        Ok(it["fields"]["hits"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|h| Hit {
                        id: s(&h["id"]),
                        title: s(&h["title"]),
                        kind: s(&h["type"]),
                        marks: strings(&h["marks"])
                            .iter()
                            .filter_map(|m| Mark::parse(m))
                            .collect(),
                        applies: String::new(),
                        snippet: s(&h["snippet"]),
                        pinned: h["pinned"].as_bool() == Some(true),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn article(&mut self, id: &str) -> Result<Article> {
        let it = self.get(id)?;
        let f = &it["fields"];
        let files = it["computed"]["files"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|x| FileRef {
                        name: s(&x["filename"]),
                        lk: s(&x["current"]["link"]),
                        blob: s(&x["current"]["blob"]),
                        size: x["current"]["size"].as_u64().unwrap_or(0),
                        mime: s(&x["current"]["mime"]),
                        versions: x["versions"].as_u64().unwrap_or(1) as usize,
                        caption: s(&x["current"]["caption"]),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let me = s(&it["id"]);
        let links = it["computed"]["links"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|l| LinkRef {
                        target: {
                            let t = if l["to"].is_string() {
                                s(&l["to"])
                            } else {
                                s(&l["from"])
                            };
                            if t == me { s(&l["from"]) } else { t }
                        },
                        title: String::new(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let v = version(if it["v"].is_null() {
            &it["version"]
        } else {
            &it["v"]
        });
        let (body, notes) = (long(&f["body"]), long(&f["notes"]));
        self.read.insert(
            me.clone(),
            LongText {
                version: v,
                why: s(&f["why"]),
                body: body.clone(),
                notes: notes.clone(),
            },
        );
        Ok(Article {
            id: me,
            version: v,
            title: s(&f["title"]),
            kind: s(&f["type"]),
            area: s(&f["area"]),
            why: s(&f["why"]),
            body,
            notes,
            tags: strings(&f["tags"]),
            need: strings(&f["need"]),
            applies: applies_text(&f["applies"]),
            claims: f["claims"]
                .as_array()
                .map(|a| a.iter().map(claim_of).collect())
                .unwrap_or_default(),
            files,
            links,
            favorite: f["favorite"].as_bool() == Some(true),
            pinned: f["pinned"].as_bool() == Some(true),
            updated: format!(
                "updated {} by {}",
                ago(&it["updated"]["t"]),
                s(&it["updated"]["agent"])
            ),
        })
    }

    fn related(&mut self, id: &str) -> Result<Vec<Related>> {
        let it = self.get(&format!("@codex/related/{id}"))?;
        Ok(it["fields"]["related"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|r| Related {
                        id: s(&r["id"]),
                        title: s(&r["title"]),
                        why: s(&r["why"]),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn history(&mut self, id: &str) -> Result<Vec<HistoryRow>> {
        let it = self.get(&format!("@codex/versions/{id}"))?;
        Ok(it["fields"]["versions"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|r| HistoryRow {
                        version: version(&r["v"]),
                        when: ago(&r["at"]),
                        by: s(&r["by"]),
                        what: strings(&r["fields"]).join(", "),
                        reason: reason_text(r),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn diff(&mut self, id: &str, from: u32, to: u32) -> Result<String> {
        let it = self.get(&format!("@codex/diff/{id}/{from}/{to}"))?;
        let mut out = String::new();
        for c in it["fields"]["changes"].as_array().into_iter().flatten() {
            out += &format!("@@ {}\n", s(&c["field"]));
            if let Some(d) = c["diff"].as_str() {
                out += &clean_keep_lines(d);
                out.push('\n');
            } else {
                out += &format!("- {}\n+ {}\n", c["from"], c["to"]);
            }
        }
        Ok(out)
    }

    fn save(&mut self, d: &Draft) -> Result<(String, u32)> {
        let mut fields = serde_json::Map::new();
        fields.insert("title".into(), json!(d.title));
        fields.insert("type".into(), json!(d.kind));
        for (k, v) in [
            ("area", &d.area),
            ("why", &d.why),
            ("body", &d.body),
            ("notes", &d.notes),
        ] {
            if !v.is_empty() || d.id.is_some() {
                fields.insert(k.into(), json!(v));
            }
        }
        fields.insert("tags".into(), json!(d.tags));
        fields.insert("need".into(), json!(d.need));
        fields.insert(
            "claims".into(),
            Value::Array(d.claims.iter().map(claim_json).collect()),
        );
        if !d.applies.is_empty() {
            fields.insert("applies".into(), applies_obj(&d.applies));
        }
        let mut ops = Vec::new();
        let target = match &d.id {
            None => {
                let links: Vec<Value> = d
                    .links
                    .iter()
                    .map(|t| json!({"type": "relates", "to": t}))
                    .collect();
                ops.push(json!({"op": "create", "kind": "article", "as": "$a", "fields": fields, "links": links}));
                "$a".to_owned()
            }
            Some(id) => {
                // An untouched text stays as stored. The read is a cleaned
                // copy, and the editor also trims what it sends.
                if let Some(r) = self.read.get(id).filter(|r| Some(r.version) == d.version) {
                    for (k, sent, was, edited) in [
                        ("why", &d.why, &r.why, r.why.trim()),
                        ("body", &d.body, &r.body, r.body.trim_end()),
                        ("notes", &d.notes, &r.notes, r.notes.trim_end()),
                    ] {
                        if sent == was || sent == edited {
                            fields.remove(k);
                        }
                    }
                }
                ops.push(json!({"op": "update", "id": id,
                    "expected_version": format!("v:{}", d.version.unwrap_or(0)), "set": fields}));
                id.clone()
            }
        };
        // files go in the same call: a file always comes with an article
        if !d.files.is_empty() {
            let upkey = self.key("up");
            let up = self.call(
                "upload",
                json!({"files": d.files.iter().map(|p| json!({"path": p})).collect::<Vec<_>>(),
                       "idempotency_key": upkey}),
            )?;
            for b in up["data"]["blobs"].as_array().into_iter().flatten() {
                ops.push(json!({"op": "attach", "id": target, "blob": b["blob"], "filename": b["filename"]}));
            }
        }
        let r = self.apply("save", ops)?;
        let items = r["mws"]["items"]
            .as_array()
            .or_else(|| r["items"].as_array())
            .cloned()
            .unwrap_or_default();
        let it = items
            .iter()
            .find(|i| s(&i["id"]).starts_with("CDX-"))
            .cloned()
            .unwrap_or(Value::Null);
        let id = d.id.clone().unwrap_or_else(|| s(&it["id"]));
        if id.is_empty() {
            return Err(CodexError::new(
                "unexpected",
                "the server did not say which article it saved",
            ));
        }
        let v = version(if it["version"].is_null() {
            &it["v"]
        } else {
            &it["version"]
        });
        Ok((
            id,
            if v == 0 {
                d.version.unwrap_or(0) + 1
            } else {
                v
            },
        ))
    }

    fn rollback(&mut self, id: &str, to: u32, expected: u32) -> Result<u32> {
        self.apply(
            "rollback",
            vec![json!({"op": "rollback_article", "id": id, "to": to, "expected_version": format!("v:{expected}")})],
        )?;
        Ok(expected + 1)
    }

    fn set_flag(&mut self, id: &str, flag: &str, on: bool, expected: u32) -> Result<u32> {
        self.apply(
            "flag",
            vec![
                json!({"op": "update", "id": id, "expected_version": format!("v:{expected}"),
                "set": {flag: on}}),
            ],
        )?;
        Ok(expected + 1)
    }
}

/// Diff text keeps its line breaks and loses control characters.
fn clean_keep_lines(d: &str) -> String {
    d.lines().map(clean).collect::<Vec<_>>().join("\n")
}

/// One shared link for many views: the key sweep starts every probe from a
/// fresh model without a new child process each time.
#[cfg(feature = "sweep")]
pub struct SharedCodex(std::rc::Rc<std::cell::RefCell<McpCodex>>);

#[cfg(feature = "sweep")]
impl ViewSource for SharedCodex {
    fn view_open(&mut self, blob: &str) -> std::result::Result<ViewDoc, String> {
        self.0.borrow_mut().view_open(blob)
    }
    fn view_page(
        &mut self,
        blob: &str,
        page: u32,
        width: u32,
    ) -> std::result::Result<Picture, String> {
        self.0.borrow_mut().view_page(blob, page, width)
    }
    fn view_texts(&mut self, blob: &str) -> std::result::Result<Vec<String>, String> {
        self.0.borrow_mut().view_texts(blob)
    }
    fn view_save(
        &mut self,
        lk: &str,
        from: &str,
        filename: &str,
        text: &str,
        key: &str,
    ) -> std::result::Result<(String, String), String> {
        self.0.borrow_mut().view_save(lk, from, filename, text, key)
    }
    fn view_comment(
        &mut self,
        owner: &str,
        text: &str,
        key: &str,
    ) -> std::result::Result<(), String> {
        self.0.borrow_mut().view_comment(owner, text, key)
    }
}

#[cfg(feature = "sweep")]
impl CodexBackend for SharedCodex {
    fn landing(&mut self) -> Result<Landing> {
        self.0.borrow_mut().landing()
    }
    fn search(&mut self, q: &str) -> Result<Vec<Hit>> {
        self.0.borrow_mut().search(q)
    }
    fn article(&mut self, id: &str) -> Result<Article> {
        self.0.borrow_mut().article(id)
    }
    fn related(&mut self, id: &str) -> Result<Vec<Related>> {
        self.0.borrow_mut().related(id)
    }
    fn history(&mut self, id: &str) -> Result<Vec<HistoryRow>> {
        self.0.borrow_mut().history(id)
    }
    fn diff(&mut self, id: &str, from: u32, to: u32) -> Result<String> {
        self.0.borrow_mut().diff(id, from, to)
    }
    fn save(&mut self, d: &Draft) -> Result<(String, u32)> {
        self.0.borrow_mut().save(d)
    }
    fn rollback(&mut self, id: &str, to: u32, expected: u32) -> Result<u32> {
        self.0.borrow_mut().rollback(id, to, expected)
    }
    fn set_flag(&mut self, id: &str, flag: &str, on: bool, expected: u32) -> Result<u32> {
        self.0.borrow_mut().set_flag(id, flag, on, expected)
    }
}

/// Fresh Codex views over one shared link, and a small seed so the sweep can
/// reach an article, its claims, history and "possibly related".
#[cfg(feature = "sweep")]
pub struct CodexFactory {
    backend: std::rc::Rc<std::cell::RefCell<McpCodex>>,
}

#[cfg(feature = "sweep")]
impl CodexFactory {
    pub fn new(spec: CommandSpec) -> CodexFactory {
        CodexFactory {
            backend: std::rc::Rc::new(std::cell::RefCell::new(McpCodex::new(Some(spec)))),
        }
    }

    /// Writes two articles (the second links the first, has a disputed claim
    /// and a second version) into the sweep's temporary ledger.
    pub fn seed(&self) -> Result<()> {
        let mut b = self.backend.borrow_mut();
        let first = Draft {
            title: "EG4 6000XP: reset the inverter".into(),
            kind: "how-to".into(),
            area: "solar.eg4".into(),
            why: "the reset steps the manual leaves out".into(),
            tags: vec!["solar".into()],
            applies: "EG4 6000XP · hw rev B · fw 3.2-3.4".into(),
            body: "# Reset\n\nHold the power button for five seconds, then wait for the beep.\n\nSee also the manual.".into(),
            claims: vec![Claim {
                mark: Mark::Tested,
                text: "five seconds is enough on rev B".into(),
                applies: "hw rev B".into(),
                source: "bench test".into(),
            }],
            ..Draft::default()
        };
        let (id, v) = b.save(&first)?;
        let second = Draft {
            title: "EG4 6000XP: firmware notes".into(),
            kind: "reference".into(),
            area: "solar.eg4".into(),
            why: "what changed between firmware versions".into(),
            tags: vec!["solar".into()],
            body: "Firmware 3.2 changed the reset hold time. Reset the inverter as in the how-to."
                .into(),
            claims: vec![Claim {
                mark: Mark::Disputed,
                text: "3.3 restores the old hold time".into(),
                applies: String::new(),
                source: "forum".into(),
            }],
            links: vec![id.clone()],
            ..Draft::default()
        };
        b.save(&second)?;
        // a second version of the first, so the history has something to show
        let mut again = first;
        again.id = Some(id);
        again.version = Some(v);
        again
            .body
            .push_str("\n\nIf it still hangs, unplug the battery first.");
        b.save(&again)?;
        Ok(())
    }

    /// A new Codex view; it reads on first use, on the shared link.
    pub fn lens(&self) -> Box<dyn flynnos_ui_core::Lens> {
        Box::new(flynnos_ui_core::codex::CodexLens::new(Box::new(
            SharedCodex(self.backend.clone()),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_round_trips() {
        let o = applies_obj("EG4 6000XP · hw rev B · fw 3.2-3.4");
        assert_eq!(o["model"], "EG4 6000XP");
        assert_eq!(o["hw_rev"], "B");
        assert_eq!(applies_text(&o), "EG4 6000XP · hw rev B · fw 3.2-3.4");
        assert_eq!(applies_obj(""), json!({}));
    }

    #[test]
    fn history_reasons_read_both_shapes() {
        assert_eq!(reason_text(&json!({"reasons": ["a", "b"]})), "a; b");
        assert_eq!(reason_text(&json!({"reason": "old"})), "old");
        assert_eq!(reason_text(&json!({})), "");
    }

    #[test]
    fn versions_read_both_ways() {
        assert_eq!(version(&json!("v:7")), 7);
        assert_eq!(version(&json!(3)), 3);
        assert_eq!(version(&Value::Null), 0);
    }

    #[test]
    fn without_a_link_a_read_says_so() {
        let mut c = McpCodex::new(None);
        assert_eq!(c.landing().unwrap_err().code, "no_link");
    }
}
