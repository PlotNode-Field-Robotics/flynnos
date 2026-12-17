//! The Portal's Help screen, daemon side: the GEM pages.
//!
//! The pages are the ones compiled into `flynnos-mcp` (the `flynnos-gem-pages` crate, the
//! files of `docs/gem`), the same data `get @gem` serves, so nothing is read
//! from disk when a request arrives and a client never names a path: it names
//! a kind and a page, and those are looked up in the compiled list.

use flynnos_mcp::{gem_pages, gem_search};
use flynnos_portal_api::GemSource;
use serde_json::Value;

/// The compiled-in help pages.
pub struct GemView;

impl GemSource for GemView {
    fn list(&self) -> Value {
        let mut v = gem_pages::index();
        if let Some(o) = v.as_object_mut() {
            o.remove("next");
        }
        v
    }

    fn page(&self, kind: &str, slug: &str) -> Option<Value> {
        gem_pages::page(&format!("{}{kind}/{slug}", gem_pages::PAGE_PREFIX))
    }

    fn search(&self, q: &str) -> Value {
        gem_search::search(q)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_reads_the_compiled_pages() {
        let l = GemView.list();
        assert!(l["count"].as_u64().unwrap() > 100);
        assert!(l.get("next").is_none());
        let p = GemView.page("mcp-tool", "get").unwrap();
        assert!(p["body"].as_str().unwrap().contains("# get"));
        assert!(GemView.page("mcp-tool", "no-such").is_none());
        assert!(GemView.page("mcp-tool/get", "x").is_none());
    }
}
