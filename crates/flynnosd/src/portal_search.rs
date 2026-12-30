//! `GET /api/v1/search` over the store (FT-2011): the MCP core's index, the
//! same one `recall` uses, so the service holds it once.

use flynnos_mcp::Core;
use flynnos_portal_api::SearchSource;
use serde_json::Value;
use std::sync::Arc;

pub struct PortalSearch<S: disc::Store>(pub Arc<Core<S>>);

impl<S: disc::Store + Send + Sync + 'static> SearchSource for PortalSearch<S>
where
    S::Error: std::fmt::Debug,
{
    fn search(&self, q: &str, types: &[String], open: Option<bool>) -> Value {
        self.0.portal_search(q, types, open)
    }
}
