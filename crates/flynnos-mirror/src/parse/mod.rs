//! Parsers: markdown text in, plain structs out. Each is pure and keeps the
//! verbatim text of every section, so the renderers can give it back.

pub mod ddec;
pub mod fdec;
pub mod head;
pub mod hints;
pub mod instr;
pub mod pending;
pub mod rules;
pub mod words;

pub use ddec::parse_d_file;
pub use fdec::parse_f_file;
pub use hints::{Hint, Outcome, SeriesId, scan_d_file, scan_f_file};
pub use instr::parse_instructions;
pub use pending::{PendingDoc, PendingItem, parse_pending};
pub use rules::parse_rules_draft;
