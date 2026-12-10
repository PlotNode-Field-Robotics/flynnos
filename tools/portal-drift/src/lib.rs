//! `portal-drift`: CI drift checks for the Portal's data-driven views
//! (build stage 5, FT-277). See `docs/gem/cli/portal-drift.md`.
//!
//! The Portal draws its Views screen from data (`registry.json`), design
//! tokens (CSS custom properties) and, later, field renderers. Each of those
//! lives in a different place and is read by different code, so each can
//! drift from the others without any single test noticing. This tool reads
//! the files and says where they disagree. It never starts the app and never
//! uses sample data: a check whose input does not exist yet is reported as
//! skipped, with the reason, not as passed.

pub mod css;
pub mod schema;

use flynnosd::portal_registry::{ACCENTS, LAYOUTS};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The command's GEM entry: name, synopsis, help.
pub const COMMANDS: &[(&str, &str, &str)] = &[
    (
        "portal-drift",
        "portal-drift [--root DIR] [--strict]",
        "checks the Portal's registry data, web page and design tokens against each other and against a generated JSON Schema; exits 1 on any drift, and with --strict also when a check had nothing to read",
    ),
    (
        "portal-drift schema",
        "portal-drift schema [--write] [--root DIR]",
        "prints the generated JSON Schema of the registry data file, or with --write saves it next to the data",
    ),
];

pub const USAGE: &str = "portal-drift [--root DIR] [--strict]
portal-drift schema [--write] [--root DIR]

Checks the Portal's data-driven views for drift (stage 5). Exits 1 on any
failure, 2 on a usage error. A check with nothing to read yet (field
renderers, overrides) is SKIP, not a pass; --strict makes a SKIP a failure.";

/// Where things are, relative to the repo root.
pub const REGISTRY: &str = "crates/flynnosd/data/registry.json";
pub const SCHEMA_FILE: &str = "crates/flynnosd/data/registry.schema.json";
pub const WEB_REGISTRY_TS: &str = "web/src/lib/registry.ts";
pub const WEB_SRC: &str = "web/src";
pub const STYLES: &str = "web/src/styles";
pub const RENDERERS: &str = "web/src/lib/renderers.json";
pub const OVERRIDES_DIR: &str = "web/src/overrides";

/// The field types of the build design (stage 5). Each needs a cell, a
/// display and an editor renderer once renderers exist.
pub const FIELD_TYPES: [&str; 12] = [
    "text",
    "markdown",
    "number",
    "date",
    "bool",
    "select",
    "link",
    "person",
    "file",
    "location",
    "reading",
    "checklist",
];
/// The three renderers every field type has.
pub const RENDERER_PARTS: [&str; 3] = ["cell", "display", "editor"];
/// The three places an override may sit (the escape hatches of stage 5).
pub const SEAMS: [&str; 3] = ["field", "template", "layout"];

/// What a run found.
#[derive(Debug, Default)]
pub struct Report {
    pub passed: Vec<String>,
    /// check name, why there was nothing to read
    pub skipped: Vec<(String, String)>,
    /// one line per problem
    pub failed: Vec<String>,
}

impl Report {
    fn run(&mut self, name: &str, found: Vec<String>) {
        if found.is_empty() {
            self.passed.push(name.to_string());
        } else {
            self.failed
                .extend(found.into_iter().map(|f| format!("{name}: {f}")));
        }
    }

    fn skip(&mut self, name: &str, why: &str) {
        self.skipped.push((name.to_string(), why.to_string()));
    }

    /// True when nothing failed (and, if `strict`, nothing was skipped).
    pub fn ok(&self, strict: bool) -> bool {
        self.failed.is_empty() && (!strict || self.skipped.is_empty())
    }
}

fn read(root: &Path, rel: &str) -> Result<String, String> {
    fs::read_to_string(root.join(rel)).map_err(|e| format!("cannot read {rel}: {e}"))
}

fn read_json(root: &Path, rel: &str) -> Result<Value, String> {
    serde_json::from_str(&read(root, rel)?).map_err(|e| format!("{rel} is not JSON: {e}"))
}

/// Files under `dir` (recursive, sorted) with one of the extensions, as
/// paths relative to `root`.
fn files_under(root: &Path, dir: &str, exts: &[&str]) -> Vec<String> {
    fn walk(base: &Path, rel: &str, exts: &[&str], out: &mut Vec<String>) {
        let Ok(rd) = fs::read_dir(base.join(rel)) else {
            return;
        };
        let mut names: Vec<(String, bool)> = rd
            .flatten()
            .map(|e| {
                (
                    e.file_name().to_string_lossy().into_owned(),
                    e.path().is_dir(),
                )
            })
            .collect();
        names.sort();
        for (n, is_dir) in names {
            if n == "node_modules" || n == "dist" || n.starts_with('.') {
                continue;
            }
            let r = format!("{rel}/{n}");
            if is_dir {
                walk(base, &r, exts, out);
            } else if exts.iter().any(|x| n.ends_with(&format!(".{x}"))) {
                out.push(r);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, dir, exts, &mut out);
    out
}

fn strs<'a>(v: &'a Value, key: &str) -> Vec<&'a str> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// Run every check over the repo at `root`.
pub fn check_repo(root: &Path) -> Report {
    let mut r = Report::default();
    let reg = match read_json(root, REGISTRY) {
        Ok(v) => v,
        Err(e) => {
            r.failed.push(format!("registry data: {e}"));
            return r;
        }
    };
    r.run("registry data matches its schema", schema_findings(&reg));
    r.run("committed schema is current", schema_current(root));
    r.run("views name real columns", view_findings(&reg));
    r.run(
        "web page and daemon draw the same layouts",
        layout_findings(root, &reg),
    );
    r.run("web page shows every column", column_findings(root, &reg));
    let (tokens, themes, compared) = token_scan(root);
    r.run("design tokens are defined", tokens);
    let theme_check = "theme blocks define the same tokens";
    if !themes.is_empty() {
        r.run(theme_check, themes);
    } else if compared == 0 {
        r.skip(
            theme_check,
            "no theme blocks (a [data-theme] selector next to a default :root block) exist yet, so nothing was compared",
        );
    } else {
        r.passed
            .push(format!("{theme_check} ({compared} compared)"));
    }
    match renderer_findings(root, &reg) {
        Some(f) => r.run("every field type has cell, display and editor", f),
        None => r.skip(
            "every field type has cell, display and editor",
            &format!("{RENDERERS} does not exist yet (field renderers are not built)"),
        ),
    }
    match override_findings(root) {
        Some(f) => r.run("every override is registered", f),
        None => r.skip(
            "every override is registered",
            &format!(
                "{RENDERERS} does not exist yet, so there is nothing to register overrides in"
            ),
        ),
    }
    r
}

/// The registry data against the generated schema.
pub fn schema_findings(reg: &Value) -> Vec<String> {
    let mut out = Vec::new();
    schema::unsupported_keywords(&schema::registry_schema(), "", &mut out);
    schema::validate(&schema::registry_schema(), reg, "", &mut out);
    out
}

/// The committed schema file equals the generated one.
pub fn schema_current(root: &Path) -> Vec<String> {
    match read(root, SCHEMA_FILE) {
        Err(e) => vec![format!("{e}; run `portal-drift schema --write`")],
        Ok(have) if have == schema::registry_schema_text() => vec![],
        Ok(_) => vec![format!(
            "{SCHEMA_FILE} is out of date; run `portal-drift schema --write` and commit it"
        )],
    }
}

/// Views name columns that exist; sorts and filters are on columns that
/// allow them; default views exist; layouts are declared.
pub fn view_findings(reg: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let cols: Vec<&Value> = reg
        .get("columns")
        .and_then(Value::as_array)
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    let mut names = BTreeSet::new();
    let mut sortable = BTreeSet::new();
    let mut filterable = BTreeSet::new();
    for c in &cols {
        let Some(n) = c.get("name").and_then(Value::as_str) else {
            continue;
        };
        if !names.insert(n) {
            out.push(format!("column {n} is listed twice"));
        }
        if c.get("sort").and_then(Value::as_bool) == Some(true) {
            sortable.insert(n);
        }
        if c.get("filter").and_then(Value::as_bool) == Some(true) {
            filterable.insert(n);
        }
    }
    let declared: BTreeSet<&str> = strs(reg, "layouts").into_iter().collect();
    if let Some(p) = reg.get("item_path").and_then(Value::as_str)
        && !(p.starts_with('/') && p.contains("{id}"))
    {
        out.push("item_path must be a path with {id} in it".into());
    }

    let check_views = |out: &mut Vec<String>, whose: &str, list: Option<&Value>| -> Vec<String> {
        let mut ids = Vec::new();
        let Some(list) = list.and_then(Value::as_array) else {
            return ids;
        };
        let mut seen = BTreeSet::new();
        for v in list {
            let id = v.get("id").and_then(Value::as_str).unwrap_or("?");
            let what = format!("view {id} of {whose}");
            if !seen.insert(id) {
                out.push(format!("{whose} has two views called {id}"));
            }
            ids.push(id.to_string());
            if let Some(l) = v.get("layout").and_then(Value::as_str)
                && !declared.contains(l)
            {
                out.push(format!(
                    "{what} uses layout {l}, which \"layouts\" does not list"
                ));
            }
            for c in strs(v, "columns") {
                if !names.contains(c) {
                    out.push(format!(
                        "{what} names the column {c:?}, which does not exist"
                    ));
                }
            }
            if let Some(c) = v
                .get("sort")
                .and_then(|s| s.get("column"))
                .and_then(Value::as_str)
                && !sortable.contains(c)
            {
                out.push(format!("{what} sorts on {c:?}, which cannot be sorted"));
            }
            for f in strs(v, "filters") {
                if !filterable.contains(f) {
                    out.push(format!("{what} filters on {f:?}, which cannot be filtered"));
                }
            }
        }
        ids
    };

    let default_ids = check_views(&mut out, "the default views", reg.get("default_views"));
    if let Some(kinds) = reg.get("kinds").and_then(Value::as_object) {
        for (name, k) in kinds {
            let own = check_views(&mut out, &format!("kind {name}"), k.get("views"));
            let ids = if k.get("views").is_some() {
                &own
            } else {
                &default_ids
            };
            if let Some(d) = k.get("default_view").and_then(Value::as_str)
                && !ids.iter().any(|i| i == d)
            {
                out.push(format!(
                    "kind {name} default_view {d:?} is not one of its views"
                ));
            }
        }
    }
    out
}

/// The quoted words inside the first `[ ... ]` after `marker`.
/// `marker` counts only where it is declared: followed by `=` or `:`, not
/// where it is merely used (`typeof X`, `X as ...`). After it the list starts
/// at the first `[` after the next `=`, so `X: readonly string[] = [...]` works.
fn quoted_list(text: &str, marker: &str) -> Option<Vec<String>> {
    let mut from = 0;
    let rest = loop {
        let at = from + text[from..].find(marker)?;
        let after = &text[at + marker.len()..];
        let before_ok = !text[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_');
        let t = after.trim_start();
        if before_ok && (t.starts_with('=') || t.starts_with(':')) {
            let eq = t.find('=')?;
            break &t[eq + 1..];
        }
        from = at + marker.len();
    };
    let open = rest.find('[')?;
    let close = rest[open..].find(']')? + open;
    let mut out = Vec::new();
    let mut cur: Option<(char, String)> = None;
    for c in rest[open + 1..close].chars() {
        match (&mut cur, c) {
            (None, '\'' | '"') => cur = Some((c, String::new())),
            (Some((q, s)), c) if c == *q => {
                out.push(std::mem::take(s));
                cur = None;
            }
            (Some((_, s)), c) => s.push(c),
            _ => {}
        }
    }
    Some(out)
}

/// The page draws the layouts the daemon allows, and the data lists none
/// the page cannot draw.
pub fn layout_findings(root: &Path, reg: &Value) -> Vec<String> {
    let ts = match read(root, WEB_REGISTRY_TS) {
        Ok(t) => t,
        Err(e) => return vec![e],
    };
    let Some(drawn) = quoted_list(&ts, "DRAWN_LAYOUTS") else {
        return vec![format!("{WEB_REGISTRY_TS} has no DRAWN_LAYOUTS list")];
    };
    let drawn: BTreeSet<&str> = drawn.iter().map(String::as_str).collect();
    let allowed: BTreeSet<&str> = LAYOUTS.iter().copied().collect();
    let mut out = Vec::new();
    for l in allowed.difference(&drawn) {
        out.push(format!(
            "the daemon allows layout {l} but the page's DRAWN_LAYOUTS does not draw it"
        ));
    }
    for l in drawn.difference(&allowed) {
        out.push(format!(
            "the page draws layout {l} but the daemon's LAYOUTS does not allow it"
        ));
    }
    for l in strs(reg, "layouts") {
        if !drawn.contains(l) {
            out.push(format!(
                "registry.json lists layout {l}, which the page cannot draw"
            ));
        }
    }
    out
}

/// The names in the top-level `switch` of the `cellText` function: every
/// `case 'x'`, `case "x"` or `` case `x` `` at the switch's own depth (so
/// `case 'x': {`, `case 'x': return y;` and `case 'a': case 'b':` all count),
/// not those of a nested switch, a string or a comment, and not after the
/// function ends. `None` when there is no such function.
pub fn cell_text_cases(ts: &str) -> Option<BTreeSet<String>> {
    let start = ts.find("function cellText")?;
    let c: Vec<char> = ts[start..].chars().collect();
    let mut cases = BTreeSet::new();
    let (mut i, mut depth) = (0usize, 0usize);
    let mut entered = false;
    let mut switch_seen = false;
    let mut pending_switch = false;
    let mut switch_depth: Option<usize> = None;
    let lit = |i: usize| -> (String, usize) {
        let q = c[i];
        let mut j = i + 1;
        let mut s = String::new();
        while j < c.len() && c[j] != q {
            if c[j] == '\\' && j + 1 < c.len() {
                j += 1;
            }
            s.push(c[j]);
            j += 1;
        }
        (s, j + 1)
    };
    while i < c.len() {
        let ch = c[i];
        if ch == '/' && c.get(i + 1) == Some(&'/') {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
        } else if ch == '/' && c.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < c.len() && !(c[i] == '*' && c[i + 1] == '/') {
                i += 1;
            }
            i += 2;
        } else if matches!(ch, '\'' | '"' | '`') {
            i = lit(i).1;
        } else if ch == '{' {
            depth += 1;
            entered = true;
            if pending_switch {
                pending_switch = false;
                switch_depth = Some(depth);
            }
            i += 1;
        } else if ch == '}' {
            depth = depth.saturating_sub(1);
            i += 1;
            if entered && depth == 0 {
                break;
            }
        } else if ch.is_alphabetic() || ch == '_' || ch == '$' {
            let w0 = i;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_' || c[i] == '$') {
                i += 1;
            }
            let word: String = c[w0..i].iter().collect();
            if word == "switch" && entered && !switch_seen {
                switch_seen = true;
                pending_switch = true;
            } else if word == "case" && switch_depth == Some(depth) {
                let mut j = i;
                while j < c.len() && c[j].is_whitespace() {
                    j += 1;
                }
                if j < c.len() && matches!(c[j], '\'' | '"' | '`') {
                    let (name, end) = lit(j);
                    cases.insert(name);
                    i = end;
                }
            }
        } else {
            i += 1;
        }
    }
    Some(cases)
}

/// Every column the data names is one `cellText` in the page can show;
/// otherwise the cell would be blank.
pub fn column_findings(root: &Path, reg: &Value) -> Vec<String> {
    let ts = match read(root, WEB_REGISTRY_TS) {
        Ok(t) => t,
        Err(e) => return vec![e],
    };
    let Some(cases) = cell_text_cases(&ts) else {
        return vec![format!("{WEB_REGISTRY_TS} has no cellText function")];
    };
    let mut out = Vec::new();
    if let Some(cols) = reg.get("columns").and_then(Value::as_array) {
        for c in cols {
            if let Some(n) = c.get("name").and_then(Value::as_str)
                && !cases.contains(n)
            {
                out.push(format!(
                    "column {n} is in registry.json but cellText in the page has no case for it, so its cells would be blank"
                ));
            }
        }
    }
    out
}

/// Token files: `tokens*.css` and `themes*.css` under the styles folder.
fn is_token_file(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.starts_with("tokens") || name.starts_with("themes")
}

/// Tokens: the accent names are defined, a theme block defines what the
/// default block does, and no `var(--x)` (without a fallback) names a
/// property that nothing declares.
pub fn token_findings(root: &Path) -> Vec<String> {
    token_scan(root).0
}

/// What the theme parity check found and how many theme blocks it compared.
pub fn theme_findings(root: &Path) -> (Vec<String>, usize) {
    let s = token_scan(root);
    (s.1, s.2)
}

/// (token findings, theme findings, theme blocks compared)
fn token_scan(root: &Path) -> (Vec<String>, Vec<String>, usize) {
    let mut out = Vec::new();
    let mut themes_out = Vec::new();
    let mut compared = 0usize;
    let css_files = files_under(root, STYLES, &["css"]);
    let token_files: Vec<&String> = css_files.iter().filter(|f| is_token_file(f)).collect();
    if token_files.is_empty() {
        return (
            vec![format!("no tokens*.css or themes*.css under {STYLES}")],
            vec![],
            0,
        );
    }
    let mut token_defs = BTreeSet::new();
    for f in &token_files {
        let text = match read(root, f) {
            Ok(t) => t,
            Err(e) => {
                out.push(e);
                continue;
            }
        };
        let blocks = css::blocks(&text);
        for b in &blocks {
            token_defs.extend(b.props.iter().cloned());
        }
        // Themes: every theme block defines what the default block defines.
        let default = blocks
            .iter()
            .find(|b| b.selector.split(',').any(|s| s.trim() == ":root") && !b.props.is_empty());
        let themed: Vec<&css::Block> = blocks
            .iter()
            .filter(|b| b.selector.contains("data-theme"))
            .collect();
        if let (Some(base), false) = (default, themed.is_empty()) {
            let base_set: BTreeSet<&String> = base.props.iter().collect();
            for t in themed.iter().filter(|t| !std::ptr::eq(**t, base)) {
                let have: BTreeSet<&String> = t.props.iter().collect();
                compared += 1;
                for m in base_set.difference(&have) {
                    themes_out.push(format!(
                        "{f}: theme block `{}` does not define {m}",
                        t.selector
                    ));
                }
                for x in have.difference(&base_set) {
                    themes_out.push(format!(
                        "{f}: theme block `{}` defines {x}, which the default block does not",
                        t.selector
                    ));
                }
            }
        }
    }
    for a in ACCENTS.iter().filter(|a| **a != "plain") {
        let name = format!("--{a}");
        if !token_defs.contains(&name) {
            out.push(format!(
                "accent {a} (daemon ACCENTS) has no token {name} in the token files"
            ));
        }
    }

    // Uses against declarations, over everything the page ships.
    let files = files_under(root, WEB_SRC, &["css", "svelte", "ts"]);
    let mut texts = Vec::new();
    let mut declared = token_defs.clone();
    for f in &files {
        if let Ok(t) = read(root, f) {
            declared.extend(css::declared_anywhere(&t));
            texts.push((f.clone(), t));
        }
    }
    for (f, t) in &texts {
        let mut seen = BTreeSet::new();
        for (name, fallback) in css::var_uses(t) {
            if !fallback && !declared.contains(&name) && seen.insert(name.clone()) {
                out.push(format!(
                    "{f}: var({name}) is not declared by any token or style"
                ));
            }
        }
    }
    (out, themes_out, compared)
}

/// Field renderers: `None` when the manifest does not exist yet.
///
/// The manifest is `web/src/lib/renderers.json`:
/// `{"format": 1, "field_types": {"<type>": {"cell": "<file>", "display":
/// "<file>", "editor": "<file>"}}, "overrides": [...]}`, files relative to
/// `web/src`. A field type is needed for every column type in the registry
/// data and every type in [`FIELD_TYPES`].
pub fn renderer_findings(root: &Path, reg: &Value) -> Option<Vec<String>> {
    let man = match read_json(root, RENDERERS) {
        Ok(v) => v,
        Err(_) if !root.join(RENDERERS).exists() => return None,
        Err(e) => return Some(vec![e]),
    };
    let mut out = Vec::new();
    if man.get("format") != Some(&Value::from(1)) {
        out.push("format must be 1".into());
    }
    let types = man.get("field_types").and_then(Value::as_object);
    let mut needed: BTreeSet<String> = FIELD_TYPES.iter().map(|s| s.to_string()).collect();
    if let Some(cols) = reg.get("columns").and_then(Value::as_array) {
        for c in cols {
            if let Some(t) = c.get("type").and_then(Value::as_str) {
                needed.insert(t.to_string());
            }
        }
    }
    for t in &needed {
        let entry = types.and_then(|m| m.get(t));
        for part in RENDERER_PARTS {
            match entry.and_then(|e| e.get(part)).and_then(Value::as_str) {
                None => out.push(format!("field type {t} has no {part} renderer")),
                Some(file) => {
                    if !root.join(WEB_SRC).join(file).is_file() {
                        out.push(format!(
                            "field type {t}: {part} renderer {file} is not a file under {WEB_SRC}"
                        ));
                    }
                }
            }
        }
    }
    if let Some(m) = types {
        for (t, e) in m {
            if !needed.contains(t) {
                out.push(format!(
                    "field type {t} is in the manifest but nothing uses it"
                ));
            }
            for k in e.as_object().into_iter().flat_map(|o| o.keys()) {
                if !RENDERER_PARTS.contains(&k.as_str()) {
                    out.push(format!("field type {t} has an unknown renderer part {k}"));
                }
            }
        }
    }
    Some(out)
}

/// Overrides: `None` when the manifest does not exist yet.
///
/// Every `{"seam", "file", ...}` entry names an existing file under
/// `web/src`, uses a seam in [`SEAMS`] with the keys that seam needs
/// (`field`: kind and field; `template`: kind; `layout`: name), and no two
/// entries claim the same place. Every file under `web/src/overrides/` is
/// registered.
pub fn override_findings(root: &Path) -> Option<Vec<String>> {
    let man = match read_json(root, RENDERERS) {
        Ok(v) => v,
        Err(_) if !root.join(RENDERERS).exists() => return None,
        Err(e) => return Some(vec![e]),
    };
    let mut out = Vec::new();
    let list = man
        .get("overrides")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut files = BTreeSet::new();
    let mut places = BTreeSet::new();
    for o in &list {
        let seam = o.get("seam").and_then(Value::as_str).unwrap_or("");
        let file = o.get("file").and_then(Value::as_str).unwrap_or("");
        let get = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("");
        let need: &[&str] = match seam {
            "field" => &["kind", "field"],
            "template" => &["kind"],
            "layout" => &["name"],
            _ => {
                out.push(format!(
                    "override of {file:?} has seam {seam:?}; the seams are {}",
                    SEAMS.join(", ")
                ));
                continue;
            }
        };
        for k in need {
            if get(k).is_empty() {
                out.push(format!("{seam} override of {file:?} needs \"{k}\""));
            }
        }
        let place = format!("{seam}:{}:{}:{}", get("kind"), get("field"), get("name"));
        if !places.insert(place.clone()) {
            out.push(format!("two overrides claim {place}"));
        }
        if file.is_empty() || !root.join(WEB_SRC).join(file).is_file() {
            out.push(format!(
                "override file {file:?} is not a file under {WEB_SRC}"
            ));
        }
        files.insert(file.to_string());
    }
    let prefix = format!("{WEB_SRC}/");
    for f in files_under(root, OVERRIDES_DIR, &["svelte", "ts", "css"]) {
        let rel = f.strip_prefix(&prefix).unwrap_or(&f);
        if !files.contains(rel) {
            out.push(format!(
                "{f} is under overrides/ but is not registered in {RENDERERS}"
            ));
        }
    }
    Some(out)
}

/// Write the generated schema next to the data.
pub fn write_schema(root: &Path) -> Result<PathBuf, String> {
    let p = root.join(SCHEMA_FILE);
    fs::write(&p, schema::registry_schema_text()).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(p)
}

#[cfg(test)]
mod tests;
