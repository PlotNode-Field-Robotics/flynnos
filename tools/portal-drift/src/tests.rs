//! Checks over small synthetic trees written to a temp folder. No real data.

use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

struct Tree(PathBuf);

impl Tree {
    fn new() -> Tree {
        let p = std::env::temp_dir().join(format!(
            "portal-drift-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&p);
        let t = Tree(p);
        t.put(
            REGISTRY,
            &serde_json::to_string_pretty(&good_registry()).unwrap(),
        );
        t.put(
            WEB_REGISTRY_TS,
            "export const DRAWN_LAYOUTS = ['list', 'table'] as const;\n\
             export function cellText(item: I, column: string): string {\n\
             \x20 switch (column) {\n    case 'id':\n      return item.id;\n    case 'title':\n      return '';\n    default:\n      return '';\n  }\n}\n\
             export const after = 1;\n",
        );
        t.put(
            &format!("{STYLES}/tokens.css"),
            ":root { --live: #0ff; --needs: #fa0; --up: #0f0; --down: #f00; --sp-1: 4px; }",
        );
        t.put(
            &format!("{WEB_SRC}/App.svelte"),
            "<style>.a { padding: var(--sp-1); color: var(--live, red); }</style>",
        );
        write_schema_into(&t);
        t
    }

    fn put(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn root(&self) -> &Path {
        &self.0
    }

    fn fails(&self) -> String {
        check_repo(&self.0).failed.join("\n")
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_schema_into(t: &Tree) {
    t.put(SCHEMA_FILE, &schema::registry_schema_text());
}

fn good_registry() -> Value {
    json!({
        "format": 1,
        "item_path": "/i/{id}",
        "layouts": ["list", "table"],
        "columns": [
            {"name": "id", "label": "ID", "type": "text", "sort": true, "filter": false},
            {"name": "title", "label": "Title", "type": "text", "sort": true, "filter": false}
        ],
        "default_views": [
            {"id": "list", "label": "List", "layout": "list", "columns": ["title"],
             "sort": {"column": "title", "dir": "asc"}, "filters": []}
        ],
        "kinds": {"task": {"label": "Tasks", "accent": "live", "default_view": "list"}}
    })
}

#[test]
fn a_consistent_tree_passes_and_skips_only_what_is_not_built() {
    let t = Tree::new();
    let r = check_repo(t.root());
    assert!(r.failed.is_empty(), "{:?}", r.failed);
    assert_eq!(r.passed.len(), 6, "{:?}", r.passed);
    assert_eq!(r.skipped.len(), 2);
    assert!(r.ok(false));
    assert!(!r.ok(true), "--strict must fail on a skip");
}

#[test]
fn a_missing_registry_fails_instead_of_passing_silently() {
    let t = Tree::new();
    fs::remove_file(t.root().join(REGISTRY)).unwrap();
    assert!(
        t.fails().contains("registry data: cannot read"),
        "{}",
        t.fails()
    );
}

#[test]
fn a_stale_or_missing_schema_file_is_found() {
    let t = Tree::new();
    t.put(SCHEMA_FILE, "{}\n");
    assert!(t.fails().contains("out of date"), "{}", t.fails());
    fs::remove_file(t.root().join(SCHEMA_FILE)).unwrap();
    assert!(t.fails().contains("schema --write"), "{}", t.fails());
}

#[test]
fn views_must_name_real_columns_and_allowed_sorts_and_filters() {
    let t = Tree::new();
    let mut r = good_registry();
    r["default_views"][0]["columns"] = json!(["title", "ghost"]);
    r["default_views"][0]["sort"] = json!({"column": "ghost", "dir": "asc"});
    r["default_views"][0]["filters"] = json!(["title"]);
    r["kinds"]["task"]["default_view"] = json!("nope");
    t.put(REGISTRY, &r.to_string());
    let f = t.fails();
    assert!(f.contains("names the column \"ghost\""), "{f}");
    assert!(f.contains("sorts on \"ghost\""), "{f}");
    assert!(
        f.contains("filters on \"title\", which cannot be filtered"),
        "{f}"
    );
    assert!(f.contains("default_view \"nope\""), "{f}");
}

#[test]
fn a_misspelt_registry_key_fails_the_schema_check() {
    let t = Tree::new();
    let mut r = good_registry();
    r["kinds"]["task"]["acent"] = json!("live");
    t.put(REGISTRY, &r.to_string());
    assert!(t.fails().contains("unknown key \"acent\""), "{}", t.fails());
}

#[test]
fn the_page_and_daemon_must_agree_on_layouts() {
    let t = Tree::new();
    let ts = fs::read_to_string(t.root().join(WEB_REGISTRY_TS)).unwrap();
    t.put(
        WEB_REGISTRY_TS,
        &ts.replace("['list', 'table']", "['list']"),
    );
    let f = t.fails();
    assert!(
        f.contains("allows layout table but the page's DRAWN_LAYOUTS"),
        "{f}"
    );
    assert!(
        f.contains("lists layout table, which the page cannot draw"),
        "{f}"
    );
}

#[test]
fn a_column_the_page_cannot_show_is_found() {
    let t = Tree::new();
    let mut r = good_registry();
    r["columns"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "owner", "label": "Owner", "type": "text"}));
    t.put(REGISTRY, &r.to_string());
    assert!(
        t.fails().contains("column owner is in registry.json"),
        "{}",
        t.fails()
    );
}

#[test]
fn a_cell_text_case_after_the_function_does_not_count() {
    let t = Tree::new();
    let ts = fs::read_to_string(t.root().join(WEB_REGISTRY_TS)).unwrap();
    t.put(
        WEB_REGISTRY_TS,
        &format!("{ts}function other(c: string) {{\n  switch (c) {{\n    case 'owner':\n      return 1;\n  }}\n}}\n"),
    );
    let mut r = good_registry();
    r["columns"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "owner", "label": "Owner", "type": "text"}));
    t.put(REGISTRY, &r.to_string());
    assert!(t.fails().contains("column owner"), "{}", t.fails());
}

#[test]
fn tokens_accent_use_and_themes_are_checked() {
    let t = Tree::new();
    t.put(
        &format!("{STYLES}/tokens.css"),
        ":root { --live: #0ff; --needs: #fa0; --up: #0f0; --sp-1: 4px; }",
    );
    t.put(
        &format!("{WEB_SRC}/B.svelte"),
        "<style>.b { color: var(--missing); margin: var(--sp-1); gap: var(--soft, 2px); }</style>",
    );
    t.put(
        &format!("{STYLES}/themes.css"),
        ":root, :root[data-theme='a'] { --ink: #000; --text: #fff; }\n\
         :root[data-theme='b'] { --ink: #111; --extra: #222; }\n",
    );
    let f = t.fails();
    assert!(f.contains("accent down"), "{f}");
    assert!(f.contains("var(--missing)"), "{f}");
    assert!(!f.contains("var(--soft)"), "a fallback is allowed: {f}");
    assert!(
        f.contains("theme block `:root[data-theme='b']` does not define --text"),
        "{f}"
    );
    assert!(f.contains("defines --extra"), "{f}");
}

#[test]
fn a_style_attribute_or_set_property_declares_a_token() {
    let t = Tree::new();
    t.put(
        &format!("{WEB_SRC}/C.svelte"),
        "<div style=\"--cols: 3\"></div><style>.c { width: var(--cols); height: var(--h); }</style>\n\
         <script>el.style.setProperty('--h', '1px');</script>",
    );
    assert_eq!(t.fails(), "");
}

fn manifest(drop: Option<&str>) -> String {
    let mut types = serde_json::Map::new();
    for ty in FIELD_TYPES {
        let mut e = serde_json::Map::new();
        for part in RENDERER_PARTS {
            if drop != Some(&format!("{ty}.{part}")) {
                e.insert(part.into(), json!(format!("lib/fields/{ty}-{part}.svelte")));
            }
        }
        types.insert(ty.into(), Value::Object(e));
    }
    json!({"format": 1, "field_types": types, "overrides": []}).to_string()
}

fn put_renderer_files(t: &Tree) {
    for ty in FIELD_TYPES {
        for part in RENDERER_PARTS {
            t.put(&format!("{WEB_SRC}/lib/fields/{ty}-{part}.svelte"), "");
        }
    }
}

#[test]
fn every_field_type_needs_all_three_renderers() {
    let t = Tree::new();
    put_renderer_files(&t);
    t.put(RENDERERS, &manifest(None));
    let r = check_repo(t.root());
    assert!(r.failed.is_empty(), "{:?}", r.failed);
    assert!(r.skipped.is_empty());

    t.put(RENDERERS, &manifest(Some("date.editor")));
    assert!(
        t.fails().contains("field type date has no editor renderer"),
        "{}",
        t.fails()
    );

    t.put(RENDERERS, &manifest(None));
    fs::remove_file(t.root().join(WEB_SRC).join("lib/fields/bool-cell.svelte")).unwrap();
    assert!(t.fails().contains("bool: cell renderer"), "{}", t.fails());
}

#[test]
fn a_column_type_with_no_renderer_is_found() {
    let t = Tree::new();
    put_renderer_files(&t);
    let mut r = good_registry();
    r["columns"][0]["type"] = json!("tags");
    t.put(REGISTRY, &r.to_string());
    t.put(RENDERERS, &manifest(None));
    assert!(
        t.fails().contains("field type tags has no cell renderer"),
        "{}",
        t.fails()
    );
}

#[test]
fn overrides_must_be_registered_and_well_formed() {
    let t = Tree::new();
    put_renderer_files(&t);
    t.put(&format!("{WEB_SRC}/overrides/Loose.svelte"), "");
    t.put(RENDERERS, &manifest(None));
    assert!(
        t.fails()
            .contains("overrides/Loose.svelte is under overrides/ but is not registered"),
        "{}",
        t.fails()
    );

    let mut m: Value = serde_json::from_str(&manifest(None)).unwrap();
    m["overrides"] = json!([
        {"seam": "field", "kind": "task", "field": "due", "file": "overrides/Loose.svelte"},
        {"seam": "field", "kind": "task", "field": "due", "file": "overrides/Loose.svelte"},
        {"seam": "template", "file": "overrides/Gone.svelte"},
        {"seam": "popup", "file": "overrides/Loose.svelte"}
    ]);
    t.put(RENDERERS, &m.to_string());
    let f = t.fails();
    assert!(f.contains("two overrides claim field:task:due"), "{f}");
    assert!(
        f.contains("template override of \"overrides/Gone.svelte\" needs \"kind\""),
        "{f}"
    );
    assert!(f.contains("is not a file under web/src"), "{f}");
    assert!(f.contains("seam \"popup\""), "{f}");
    assert!(!f.contains("is not registered"), "{f}");
}
