//! A string that never prints. Used for the eero session token and the MQTT
//! password. There is no `Display`, and `Debug` shows a fixed placeholder.

use std::fmt;

#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: impl Into<String>) -> Secret {
        Secret(s.into())
    }
    /// The only way to read it. Call this where the value is handed to the
    /// network or the file, never for a log line.
    pub fn expose(&self) -> &str {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<hidden>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_shows_the_value() {
        let s = Secret::new("tok-SYNTHETIC-123");
        assert_eq!(format!("{s:?}"), "Secret(<hidden>)");
        assert_eq!(format!("{s:#?}"), "Secret(<hidden>)");
        assert_eq!(s.expose(), "tok-SYNTHETIC-123");
        let wrapped = Some(s);
        assert!(!format!("{wrapped:?}").contains("SYNTHETIC"));
    }
}
