//! Where the system's own OpenSSH tools are. [`crate::reach`] runs them; no
//! Rust SSH library is used.

use std::path::{Path, PathBuf};

/// Where the OpenSSH tools may be. A fixed list, never `PATH`: the service
/// must not run an `ssh` or `ssh-keygen` that something else put first.
const TOOL_DIRS: &[&str] = &["/usr/bin", "/bin", "/usr/local/bin", "/opt/homebrew/bin"];

/// The absolute path of an OpenSSH tool, or why there is none.
pub fn tool_path(name: &str) -> Result<PathBuf, String> {
    if !matches!(name, "ssh" | "ssh-keygen") {
        return Err(format!("{name} is not a tool this runs"));
    }
    TOOL_DIRS
        .iter()
        .map(|d| Path::new(d).join(name))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            format!(
                "{name} was not found in {} (install the OpenSSH client)",
                TOOL_DIRS.join(", ")
            )
        })
}

/// Check at start that both tools are there.
pub fn check_tools() -> Result<(), String> {
    tool_path("ssh")?;
    tool_path("ssh-keygen")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_openssh_tools_are_run() {
        for bad in ["sh", "scp", "/usr/bin/ssh", "../ssh", ""] {
            assert!(tool_path(bad).unwrap_err().contains("not a tool"), "{bad}");
        }
    }
}
