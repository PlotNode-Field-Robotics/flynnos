//! Which unit and container names would the scrubber change (FT-1378)?
//! Reads names, one a line, from stdin and prints those that would.
//!
//! ```sh
//! systemctl list-units --all --plain --no-legend | awk '{print $1}' |
//!     cargo run -p kora-core --example changed_names
//! ```

use std::io::BufRead;

use kora_core::names::clean_name;

fn main() {
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let name = line.trim();
        if let Some(clean) = clean_name(name, |_| "00000000".to_string()) {
            println!("{name} -> {clean}");
        }
    }
}
