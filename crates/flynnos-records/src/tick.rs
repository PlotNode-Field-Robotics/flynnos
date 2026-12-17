//! Tick boxes in a note's body (FT-868, Notes N9). A tick box is a
//! Markdown task line: `- [ ] text`, `* [x] text`, `+ [X] text` or
//! `1. [ ] text`, indented or not. An agent may tick or untick a box in
//! Flynn's note, and nothing else in his words may change (RL-18): the
//! `tick` op flips one box's mark, and rule RC-050 lets an agent's body
//! change through only when every difference is a box's mark.

/// Where the mark of a line's tick box is (a byte offset into the line) and
/// whether it is ticked; `None` when the line is no tick box.
pub fn box_at(line: &str) -> Option<(usize, bool)> {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
        i += 1;
    }
    // the list marker: -, * or +, or a number and . or )
    match b.get(i)? {
        b'-' | b'*' | b'+' => i += 1,
        b'0'..=b'9' => {
            let start = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if i - start > 9 || !matches!(b.get(i), Some(b'.' | b')')) {
                return None;
            }
            i += 1;
        }
        _ => return None,
    }
    // at least one space, then [ mark ]
    if !matches!(b.get(i), Some(b' ' | b'\t')) {
        return None;
    }
    while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
        i += 1;
    }
    if b.get(i) != Some(&b'[') || b.get(i + 2) != Some(&b']') {
        return None;
    }
    let ticked = match b.get(i + 1)? {
        b' ' => false,
        b'x' | b'X' => true,
        _ => return None,
    };
    // the box ends the line or is followed by a space
    match b.get(i + 3) {
        None | Some(b' ' | b'\t' | b'\r') => Some((i + 1, ticked)),
        _ => None,
    }
}

/// Which lines sit inside a fenced code block (between lines that start,
/// after any indent, with three backticks or three tildes, fence lines
/// included): a `- [ ]` there is code, not a box.
fn fenced(lines: &[&str]) -> Vec<bool> {
    let mut inside = false;
    lines
        .iter()
        .map(|l| {
            let t = l.trim_start();
            if t.starts_with("```") || t.starts_with("~~~") {
                inside = !inside;
                true
            } else {
                inside
            }
        })
        .collect()
}

/// `body` with the box on line `line` (1-based, lines split at `\n`) set to
/// `done`. Every other byte stays as it was. Errors say why in plain words.
pub fn tick(body: &str, line: usize, done: bool) -> Result<String, String> {
    let lines: Vec<&str> = body.split('\n').collect();
    if line == 0 || line > lines.len() {
        return Err(format!(
            "line {line} is not in the note: it has {} lines, counted from 1",
            lines.len()
        ));
    }
    let l = lines[line - 1];
    let boxed = if fenced(&lines)[line - 1] {
        None
    } else {
        box_at(l)
    };
    let Some((at, ticked)) = boxed else {
        return Err(format!("line {line} is not a tick box (- [ ] or - [x])"));
    };
    if ticked == done {
        // already so ([x] and [X] are both ticked): nothing changes
        return Ok(body.to_owned());
    }
    let mark = if done { "x" } else { " " };
    let mut out = String::with_capacity(body.len());
    for (i, x) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if i == line - 1 {
            out.push_str(&x[..at]);
            out.push_str(mark);
            out.push_str(&x[at + 1..]);
        } else {
            out.push_str(x);
        }
    }
    Ok(out)
}

/// Do `old` and `new` differ only in the marks of tick boxes? Lines are
/// compared one by one; a line that differs must be a tick box in both, at
/// the same place, with only its mark changed.
pub fn only_boxes_differ(old: &str, new: &str) -> bool {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.split('\n').collect(), new.split('\n').collect());
    let code = fenced(&a);
    a.len() == b.len()
        && a.iter().zip(&b).zip(&code).all(|((x, y), in_code)| {
            x == y
                || !in_code
                    && match (box_at(x), box_at(y)) {
                        (Some((i, _)), Some((j, _))) => {
                            i == j
                                && x.len() == y.len()
                                && x[..i] == y[..j]
                                && x[i + 1..] == y[j + 1..]
                        }
                        _ => false,
                    }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_are_found() {
        assert_eq!(box_at("- [ ] hinge"), Some((3, false)));
        assert_eq!(box_at("  * [x] hinge"), Some((5, true)));
        assert_eq!(box_at("12. [X] hinge"), Some((5, true)));
        assert_eq!(box_at("- [ ]"), Some((3, false)));
        for no in [
            "[ ] x", "-[ ] x", "- [y] x", "- [ ]x", "text", "", "- [", "1 [ ] x",
        ] {
            assert_eq!(box_at(no), None, "{no}");
        }
    }

    #[test]
    fn a_tick_changes_one_mark_only() {
        let body = "Shed\r\n- [ ] hinge\n- [x] paint\n";
        let t = tick(body, 2, true).unwrap();
        assert_eq!(t, "Shed\r\n- [x] hinge\n- [x] paint\n");
        assert!(only_boxes_differ(body, &t));
        assert_eq!(
            tick(body, 3, false).unwrap(),
            "Shed\r\n- [ ] hinge\n- [ ] paint\n"
        );
        assert!(tick(body, 1, true).unwrap_err().contains("not a tick box"));
        assert!(tick(body, 9, true).unwrap_err().contains("not in the note"));
        assert!(tick(body, 0, true).is_err());
    }

    #[test]
    fn boxes_in_code_and_other_scripts() {
        let body = "- [ ] café ☕\n```\n- [ ] code\n```";
        let t = tick(body, 1, true).unwrap();
        assert_eq!(t, "- [x] café ☕\n```\n- [ ] code\n```");
        assert!(only_boxes_differ(body, &t));
        assert!(tick(body, 3, true).unwrap_err().contains("not a tick box"));
        assert!(!only_boxes_differ(
            body,
            "- [ ] café ☕\n```\n- [x] code\n```"
        ));
        // already ticked, either case: no change
        assert_eq!(tick("- [X] a", 1, true).unwrap(), "- [X] a");
    }

    #[test]
    fn a_word_change_is_more_than_a_box() {
        let body = "- [ ] hinge\n- [ ] paint";
        assert!(!only_boxes_differ(body, "- [x] hinges\n- [ ] paint"));
        assert!(!only_boxes_differ(body, "- [x] hinge\n- [ ] paint\n"));
        assert!(!only_boxes_differ(body, "- [ ] hinge\n- [ ]  paint"));
        assert!(!only_boxes_differ(body, "- [ ] hinge\n* [ ] paint"));
        assert!(only_boxes_differ(body, "- [x] hinge\n- [X] paint"));
        assert!(only_boxes_differ(body, body));
    }
}
