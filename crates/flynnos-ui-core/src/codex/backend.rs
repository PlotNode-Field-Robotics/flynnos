//! The data trait the Codex view talks through. PORTAL's client over MCP
//! implements it (reads are `get @codex...`, writes are `plan` + `apply`);
//! tests use [`super::FakeCodex`]. The view adds no write path of its own.

use super::data::{Article, Draft, HistoryRow, Hit, Landing, Related};
use std::fmt;

/// A refused call, with the server's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexError {
    pub code: String,
    pub message: String,
}

impl CodexError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        CodexError {
            code: code.to_owned(),
            message: message.into(),
        }
    }
}

impl fmt::Display for CodexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for CodexError {}

pub type Result<T> = std::result::Result<T, CodexError>;

/// It is also the shared viewer's source ([`crate::viewer::ViewSource`]), so
/// a stored file opens in the same window tickets use.
pub trait CodexBackend: crate::viewer::ViewSource {
    fn landing(&mut self) -> Result<Landing>;
    /// `words and filters` as `get @codex/search/...` takes them.
    fn search(&mut self, query: &str) -> Result<Vec<Hit>>;
    fn article(&mut self, id: &str) -> Result<Article>;
    fn related(&mut self, id: &str) -> Result<Vec<Related>>;
    fn history(&mut self, id: &str) -> Result<Vec<HistoryRow>>;
    /// A line diff of the article's text from one version to another.
    fn diff(&mut self, id: &str, from: u32, to: u32) -> Result<String>;
    /// Create (no `id`) or update (`id` and `version`, the `expected_version`).
    /// Returns the id and the new version.
    fn save(&mut self, draft: &Draft) -> Result<(String, u32)>;
    /// `rollback_article` to version `to`; returns the new version.
    fn rollback(&mut self, id: &str, to: u32, expected: u32) -> Result<u32>;
    /// Turn `favorite` or `pinned` on or off; returns the new version.
    fn set_flag(&mut self, id: &str, flag: &str, on: bool, expected: u32) -> Result<u32>;
}
