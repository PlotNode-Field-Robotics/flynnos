//! Just enough CSS reading for the token checks: which custom properties
//! (`--name`) each rule block declares, and which `var(--name)` a file uses.

/// One rule block: its selector text and the custom properties it declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub selector: String,
    pub props: Vec<String>,
}

/// Remove `/* ... */` comments.
pub fn strip_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        match rest[i + 2..].find("*/") {
            Some(j) => rest = &rest[i + 2 + j + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

fn decl_name(decl: &str) -> Option<String> {
    let d = decl.trim();
    if !d.starts_with("--") {
        return None;
    }
    let name = d.split(':').next()?.trim();
    if name.len() > 2
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        Some(name.to_string())
    } else {
        None
    }
}

/// The rule blocks of a stylesheet. At-rules that only wrap other rules
/// (`@media`, `@supports`) are looked through; blocks of other at-rules
/// (`@font-face`) are dropped.
pub fn blocks(css: &str) -> Vec<Block> {
    let css = strip_comments(css);
    let mut out = Vec::new();
    // (selector, props)
    let mut stack: Vec<(String, Vec<String>)> = Vec::new();
    let mut buf = String::new();
    let mut quote: Option<char> = None;
    let mut parens = 0usize;
    for c in css.chars() {
        if let Some(q) = quote {
            buf.push(c);
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                buf.push(c);
            }
            '(' => {
                parens += 1;
                buf.push(c);
            }
            ')' => {
                parens = parens.saturating_sub(1);
                buf.push(c);
            }
            '{' if parens == 0 => {
                stack.push((buf.trim().to_string(), Vec::new()));
                buf.clear();
            }
            ';' if parens == 0 => {
                if let (Some(top), Some(n)) = (stack.last_mut(), decl_name(&buf)) {
                    top.1.push(n);
                }
                buf.clear();
            }
            '}' if parens == 0 => {
                if let (Some(top), Some(n)) = (stack.last_mut(), decl_name(&buf)) {
                    top.1.push(n);
                }
                buf.clear();
                if let Some((selector, props)) = stack.pop()
                    && !selector.starts_with('@')
                {
                    out.push(Block { selector, props });
                }
            }
            _ => buf.push(c),
        }
    }
    out
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

/// Every `var(--name)` in `text`, as `(name, has_fallback)`.
pub fn var_uses(text: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("var(") {
        rest = &rest[i + 4..];
        let t = rest.trim_start();
        if let Some(after) = t.strip_prefix("--") {
            let end = after
                .find(|c: char| !is_name_char(c))
                .unwrap_or(after.len());
            let name = format!("--{}", &after[..end]);
            let has_fallback = after[end..].trim_start().starts_with(',');
            if end > 0 {
                out.push((name, has_fallback));
            }
        }
    }
    out
}

/// Custom properties declared anywhere in `text`: `--name:` in a stylesheet,
/// a style attribute or an object literal, or `'--name'` handed to
/// `setProperty`.
pub fn declared_anywhere(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while let Some(p) = text[i..].find("--") {
        let start = i + p;
        // a longer dash run (`---`) or a name glued to a word is not a property
        let prev = if start == 0 {
            ' '
        } else {
            bytes[start - 1] as char
        };
        let tail = &text[start + 2..];
        let end = tail.find(|c: char| !is_name_char(c)).unwrap_or(tail.len());
        i = start + 2 + end.max(1);
        if end == 0 || is_name_char(prev) {
            continue;
        }
        let after = tail[end..].trim_start();
        let quoted = (prev == '\'' || prev == '"') && after.starts_with(prev);
        if after.starts_with(':') || quoted {
            out.push(format!("--{}", &tail[..end]));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_list_declared_properties_and_look_through_media() {
        let css = "/* c */ :root, :root[data-theme='a'] { --x: 1; --y: url(a;b); color: red }\n\
                   @media (min-width: 600px) { :root { --z: 2 } }\n\
                   @font-face { font-family: F; --not: 1 }\n\
                   :root[data-theme='b'] { --x: 3 }";
        let b = blocks(css);
        assert_eq!(b.len(), 3, "{b:?}");
        assert_eq!(b[0].props, ["--x", "--y"]);
        assert_eq!(b[1].props, ["--z"]);
        assert_eq!(b[2].selector, ":root[data-theme='b']");
    }

    #[test]
    fn var_uses_notes_fallbacks() {
        let u = var_uses("a: var(--a); b: var( --b , 3px); c: calc(var(--c) + 1); d: var(x)");
        assert_eq!(
            u,
            [
                ("--a".into(), false),
                ("--b".into(), true),
                ("--c".into(), false)
            ]
        );
    }

    #[test]
    fn declared_anywhere_finds_styles_and_set_property() {
        let t =
            "div { --a: 1 } <p style=\"--b: 2\"> el.style.setProperty('--c', v) var(--d) x--e: 1";
        let mut d = declared_anywhere(t);
        d.sort();
        assert_eq!(d, ["--a", "--b", "--c"]);
    }
}
