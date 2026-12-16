//! A tiny glob matcher for playbook matches: `*` is any run of characters
//! (including none) and `?` is one character. Everything else is literal.
//!
//! It runs in O(text x pattern) time at worst with no recursion, so a
//! hostile line cannot blow the stack or stall it for long; inputs are
//! capped anyway ([`MAX_TEXT`]).

/// Text longer than this is matched on its first `MAX_TEXT` characters only.
pub const MAX_TEXT: usize = 16 * 1024;

/// Does `text` match `pattern`?
pub fn matches(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().take(MAX_TEXT).collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut mark = 0usize;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || (p[pi] != '*' && p[pi] == t[ti])) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}
