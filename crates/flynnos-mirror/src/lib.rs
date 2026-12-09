//! FlynnOS mirror: pure parsers, renderers and the formatting-only
//! normaliser for the design repo's markdown (Stage 3: the one-time import
//! and the nightly copy).
//!
//! * `parse`: text to plain structs, keeping every section's text verbatim.
//! * `render`: structs back to text. The importer's round-trip check and the
//!   nightly copy use the same renderers, so both sides of every comparison
//!   come from one place.
//! * `norm`: the classes of difference that count as "formatting only".
//! * `check`: the C1 (chain fidelity) and C2 (parser fidelity) functions.
//! * `manifest`: the paths the copy owns.
//! * `tree`: the one place that reads files (a given directory).
//!
//! No network, no git, no clock. Dependency: `serde_json` (the JSON summary).
//!
//! Round trips: for every parsed value `x`, `parse(render(x)) == x`; and
//! `render(parse(file))` differs from `file` only by what [`norm`] calls
//! formatting (nothing at all for the byte-exact paths in [`manifest`]).
//! Files are expected as UTF-8 text.

pub mod check;
pub mod diff;
pub mod manifest;
pub mod model;
pub mod norm;
pub mod parse;
pub mod render;
pub(crate) mod text;
pub mod tree;

pub use check::{Verdict, c1_chain_fidelity, c2_parser_fidelity, compare, render_by_path};
pub use manifest::{Fidelity, OwnedKind, classify, is_owned};
pub use model::*;
pub use norm::{FormatClass, norm_all, norm_with};
pub use tree::{FORMAT_VERSION, Tree, TreeReport, read_tree, verify_tree};
