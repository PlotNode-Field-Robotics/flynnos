//! GEM pages over `get` (U-3, #78): `get {"ids":["@gem"]}` lists the pages
//! and `get {"ids":["@gem/<kind>/<slug>"]}` reads one. The pages are the
//! files of `docs/gem`, embedded when this binary was built (`build.rs`), so
//! they are the ones written for exactly this code. Read-only, offline, no
//! store access. (The lists `gem-check` reads are in `gem.rs`.)

use serde_json::{Value, json};

include!(concat!(env!("OUT_DIR"), "/gem_pages.rs"));

/// The registry id of the page list.
pub const INDEX: &str = "@gem";
/// The prefix of one page's id: `@gem/<kind>/<slug>`.
pub const PAGE_PREFIX: &str = "@gem/";

/// A page past this size is cut (a page is a few KB; this is a guard).
const MAX_BODY: usize = 64 * 1024;

/// One page as parsed from its file.
#[derive(Debug, PartialEq, Eq)]
pub struct Page<'a> {
    pub kind: &'a str,
    pub slug: &'a str,
    pub id: String,
    pub summary: String,
    pub spec_hash: String,
    /// The text under the front matter.
    pub body: &'a str,
    /// Still the generated placeholder (nobody has written it yet).
    pub stub: bool,
}

/// Splits a page file into its front matter fields and its body. A file
/// without front matter has its slug as id and no summary.
pub fn parse<'a>(kind: &'a str, slug: &'a str, text: &'a str) -> Page<'a> {
    let (mut id, mut summary, mut hash) = (slug.to_string(), String::new(), String::new());
    let mut body = text;
    if let Some(rest) = text.strip_prefix("---\n")
        && let Some(end) = rest.find("\n---")
    {
        for line in rest[..end].lines() {
            if let Some((k, v)) = line.split_once(':') {
                let v = v.trim().to_string();
                match k.trim() {
                    "id" => id = v,
                    "summary" => summary = v,
                    "spec_hash" => hash = v,
                    _ => {}
                }
            }
        }
        body = rest[end + 4..].trim_start_matches('\n');
    }
    Page {
        kind,
        slug,
        id,
        summary,
        spec_hash: hash,
        body,
        stub: text.contains("TODO: write"),
    }
}

fn pages() -> impl Iterator<Item = Page<'static>> {
    PAGES.iter().map(|(k, s, t)| parse(k, s, t))
}

/// `get @gem`: every page's kind, slug, id and summary, and the counts.
pub fn index() -> Value {
    let mut kinds: std::collections::BTreeMap<&str, u64> = Default::default();
    let mut stubs = 0u64;
    let list: Vec<Value> = pages()
        .map(|p| {
            *kinds.entry(p.kind).or_default() += 1;
            stubs += u64::from(p.stub);
            json!({"kind": p.kind, "slug": p.slug, "id": p.id, "summary": p.summary, "stub": p.stub})
        })
        .collect();
    json!({
        "count": list.len(),
        "stubs": stubs,
        "kinds": kinds,
        "pages": list,
        "next": "get @gem/<kind>/<slug> reads one page (up to 50 per call)",
    })
}

/// `get @gem/<kind>/<slug>`: one page, or `None` when there is none.
pub fn page(id: &str) -> Option<Value> {
    let rest = id.strip_prefix(PAGE_PREFIX)?;
    let (kind, slug) = rest.split_once('/')?;
    let (k, s, t) = PAGES.iter().find(|(k, s, _)| *k == kind && *s == slug)?;
    let p = parse(k, s, t);
    let mut body = p.body;
    let mut cut = false;
    if body.len() > MAX_BODY {
        let mut i = MAX_BODY;
        while !body.is_char_boundary(i) {
            i -= 1;
        }
        body = &body[..i];
        cut = true;
    }
    Some(json!({
        "kind": p.kind, "slug": p.slug, "id": p.id, "summary": p.summary,
        "spec_hash": p.spec_hash, "stub": p.stub, "body": body, "truncated": cut,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_front_matter_and_body() {
        let t = "---\nid: get\nkind: mcp-tool\nsummary: Get items\nspec_hash: abc\n---\n\n# get\n\nText.\n";
        let p = parse("mcp-tool", "get", t);
        assert_eq!((p.id.as_str(), p.summary.as_str()), ("get", "Get items"));
        assert_eq!(p.spec_hash, "abc");
        assert_eq!(p.body, "# get\n\nText.\n");
        assert!(!p.stub);
        let bare = parse("k", "s", "no front matter\nTODO: write");
        assert_eq!(bare.id, "s");
        assert!(bare.stub);
        assert_eq!(bare.body, "no front matter\nTODO: write");
    }

    #[test]
    fn the_embedded_pages_are_listed_and_readable() {
        let ix = index();
        let n = ix["count"].as_u64().unwrap();
        assert!(n > 100, "the repository's pages are embedded: {n}");
        assert_eq!(ix["pages"].as_array().unwrap().len() as u64, n);
        // a page read matches its index row
        let row = ix["pages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["kind"] == "mcp-tool" && r["slug"] == "get")
            .expect("the get tool has a page");
        let p = page("@gem/mcp-tool/get").unwrap();
        assert_eq!(p["id"], row["id"]);
        assert!(p["body"].as_str().unwrap().contains("# get"));
        assert_eq!(p["truncated"], false);
        assert!(!p["body"].as_str().unwrap().starts_with("---"));
    }

    #[test]
    fn unknown_or_malformed_ids_are_none() {
        for id in [
            "@gem/mcp-tool/no-such",
            "@gem/nokind/get",
            "@gem/mcp-tool",
            "@gem/",
            "@gem/../../etc/passwd",
            "@gem/mcp-tool/get/extra",
            "@device/x",
        ] {
            assert!(page(id).is_none(), "{id}");
        }
    }
}
