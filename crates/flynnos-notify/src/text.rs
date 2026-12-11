//! The words. Generic by design: a count and what kind, never a ticket's
//! title or a target's name ("1 thing needs you"). The same text is used at
//! home and away (see the crate docs). Counts of zero have no text: nothing
//! is sent.

use crate::kinds::Kind;

/// The title every notification carries.
pub const TITLE: &str = "FlynnOS";

/// The body, or `None` for a count of zero.
pub fn body(kind: Kind, count: u32) -> Option<String> {
    if count == 0 {
        return None;
    }
    Some(match (kind, count) {
        (Kind::NeedsYou, 1) => "1 thing needs you".to_string(),
        (Kind::NeedsYou, n) => format!("{n} things need you"),
        (Kind::Down, 1) => "1 thing is down".to_string(),
        (Kind::Down, n) => format!("{n} things are down"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_singular_and_plural() {
        assert_eq!(body(Kind::NeedsYou, 1).unwrap(), "1 thing needs you");
        assert_eq!(body(Kind::NeedsYou, 3).unwrap(), "3 things need you");
        assert_eq!(body(Kind::Down, 1).unwrap(), "1 thing is down");
        assert_eq!(body(Kind::Down, 2).unwrap(), "2 things are down");
    }

    #[test]
    fn zero_says_nothing() {
        assert_eq!(body(Kind::NeedsYou, 0), None);
        assert_eq!(body(Kind::Down, 0), None);
    }
}
