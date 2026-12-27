//! `flynnos-copy`: the one-time importer of the design repo into FlynnOS
//! records (Stage 3 WP-E), and later the nightly copy.
//!
//! It reads a checkout with `flynnos-mirror`'s parsers, converts the plain
//! structs to record field maps in one place ([`convert`]), and writes only
//! through the normal MCP door (`brief`, `find`, `plan`, `apply`, `upload`).
//! It never opens the store. Nothing it prints or returns carries source
//! text: the dry-run report goes to a file in the private clone.
#![forbid(unsafe_code)]

pub mod check;
pub mod config;
pub mod convert;
pub mod copy;
pub mod git;
pub mod import;
pub mod lock;
pub mod report;
pub mod source;
pub mod state;
pub mod util;

pub use flynnos_door as door;
pub use flynnos_pin::{COMMANDS, pin, plugin};

#[cfg(test)]
mod tests {
    /// Each listed command is one `main` really matches, and the synopsis
    /// starts with its name.
    #[test]
    fn the_commands_list_matches_main() {
        let main = include_str!("main.rs");
        for (name, synopsis, _) in super::COMMANDS
            .iter()
            .chain(super::pin::COMMANDS)
            .chain(super::plugin::COMMANDS)
        {
            assert!(synopsis.starts_with(name), "{name}");
            let word = name.strip_prefix("flynnos-copy ").expect("the program");
            assert!(main.contains(&format!("Some(\"{word}\")")), "{name}");
        }
    }
}
