//! The tickets view (F-020, F-021, F-022; `docs/design/tickets-spec.md` §11):
//! a lens that shows tickets as a list with the full ticket beside it, and
//! edits them. It reads and writes only through [`TicketsBackend`], whose
//! methods are the MCP tools (`find`, `get`, `plan`/`apply`, ...), so it adds
//! no write path of its own. Every key is an action in the one registry.
//!
//! - [`data`]: tickets, rows, kinds and their fields, dates and money.
//! - [`backend`]: the data trait, ops, plans and receipts.
//! - [`fake`]: an in-memory service with the real rules, for tests and demos.
//! - [`vm`]: what a shell draws.
//! - [`TicketsLens`]: the lens itself (install it with `Model::install`).

pub mod backend;
mod bulk;
mod capture;
pub mod data;
pub mod fake;
mod lanes;
pub(crate) mod lens;
pub mod sanitise;
mod seen;
mod state;
pub mod vm;
mod vm_build;

pub use backend::{
    BackendError, ClaimRef, Cmp, Effects, Op, Overlap, Page, PickItem, PickKind, Plan, Query,
    Receipt, Replanned, SavedView, SortKey, StateFilter, Term, TicketsBackend,
};
pub use bulk::parse_ticket_ref;
pub use capture::{CAPTURE_MAX, recommended_index, split_lines};
pub use fake::FakeBackend;
pub use lens::TicketsLens;
pub use state::{FILTER_FIELDS, filter_to_text, parse_filter};

use std::cell::RefCell;
use std::rc::Rc;

impl<T: TicketsBackend> crate::viewer::ViewSource for Rc<RefCell<T>> {
    fn view_open(&mut self, blob: &str) -> Result<crate::viewer::ViewDoc, String> {
        self.borrow_mut().view_open(blob)
    }
    fn view_page(
        &mut self,
        blob: &str,
        page: u32,
        width: u32,
    ) -> Result<crate::viewer::Picture, String> {
        self.borrow_mut().view_page(blob, page, width)
    }
    fn view_texts(&mut self, blob: &str) -> Result<Vec<String>, String> {
        self.borrow_mut().view_texts(blob)
    }
    fn view_save(
        &mut self,
        lk: &str,
        from: &str,
        filename: &str,
        text: &str,
        key: &str,
    ) -> Result<(String, String), String> {
        self.borrow_mut().view_save(lk, from, filename, text, key)
    }
    fn view_comment(&mut self, owner: &str, text: &str, key: &str) -> Result<(), String> {
        self.borrow_mut().view_comment(owner, text, key)
    }
}

/// Lets a test (or a shell) keep a handle on the service the lens uses.
impl<T: TicketsBackend> TicketsBackend for Rc<RefCell<T>> {
    fn is_owner(&self) -> bool {
        self.borrow().is_owner()
    }
    fn views(&mut self) -> backend::Result<Vec<SavedView>> {
        self.borrow_mut().views()
    }
    fn capture(&mut self, subjects: &[String], key: &str) -> backend::Result<Receipt> {
        self.borrow_mut().capture(subjects, key)
    }
    fn today(&self) -> String {
        self.borrow().today()
    }
    fn find(&mut self, query: &Query) -> backend::Result<Page> {
        self.borrow_mut().find(query)
    }
    fn get(&mut self, id: &str) -> backend::Result<data::Ticket> {
        self.borrow_mut().get(id)
    }
    fn complete_path(&mut self, partial: &str) -> Vec<String> {
        self.borrow_mut().complete_path(partial)
    }
    fn attach_file(
        &mut self,
        id: &str,
        path: &str,
        key: &str,
        confirmed: bool,
    ) -> backend::Result<String> {
        self.borrow_mut().attach_file(id, path, key, confirmed)
    }
    fn categories(&mut self) -> backend::Result<Vec<String>> {
        self.borrow_mut().categories()
    }
    fn pick(&mut self, kind: PickKind, text: &str) -> backend::Result<Vec<PickItem>> {
        self.borrow_mut().pick(kind, text)
    }
    fn plan(&mut self, ops: &[Op]) -> backend::Result<Plan> {
        self.borrow_mut().plan(ops)
    }
    fn apply(&mut self, plan_id: &str, key: &str) -> backend::Result<Receipt> {
        self.borrow_mut().apply(plan_id, key)
    }
    fn comment(&mut self, id: &str, body: &str, key: &str) -> backend::Result<Receipt> {
        self.borrow_mut().comment(id, body, key)
    }
    fn release(
        &mut self,
        claims: &[ClaimRef],
        reason: &str,
        key: &str,
    ) -> backend::Result<Receipt> {
        self.borrow_mut().release(claims, reason, key)
    }
    fn mark_seen(&mut self, items: Option<&[(String, u32)]>, key: &str) -> backend::Result<usize> {
        self.borrow_mut().mark_seen(items, key)
    }
}
