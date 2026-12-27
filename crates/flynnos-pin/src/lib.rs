//! The two ways procedures leave FlynnOS onto a disk, both read through the
//! door: [`pin`] (a worker clone) and [`plugin`] (a Claude Code plugin). The
//! command line for both is the `flynnos-pin` program.
#![forbid(unsafe_code)]

pub(crate) use flynnos_door as door;

pub mod config;
pub mod pin;
pub mod plugin;

#[cfg(test)]
mod tests {
    /// Each listed command is one `main` really matches, and the synopsis
    /// starts with its name.
    #[test]
    fn the_commands_list_matches_main() {
        let main = include_str!("main.rs");
        for (name, synopsis, _) in super::pin::COMMANDS.iter().chain(super::plugin::COMMANDS) {
            assert!(synopsis.starts_with(name), "{name}");
            let word = name.strip_prefix("flynnos-pin ").expect("the program");
            assert!(main.contains(&format!("Some(\"{word}\")")), "{name}");
        }
    }
}
