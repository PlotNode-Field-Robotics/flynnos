//! Deferred tools (tickets-spec §8.1): outside the core profile, so they are
//! not on the first page of `tools/list` and do not count against its byte
//! budget. Clients find them by tool search: they are on the second page of
//! `tools/list` (cursor [`CURSOR`]), named in the server instructions, and
//! callable by name like any core tool.
//!
//! To add a deferred tool, append its definitions to [`defs`].

use crate::tools::ToolDef;

/// The `tools/list` cursor of the deferred page.
pub const CURSOR: &str = "deferred";

/// Every deferred tool, in a fixed order.
pub fn defs() -> Vec<ToolDef> {
    let mut v = Vec::new();
    v.extend(crate::logs::defs());
    v
}
