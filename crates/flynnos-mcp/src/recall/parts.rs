//! The parts of a status update (FT-2023), read from the headings it was
//! written with: Done, Decided, Next, Blocked and Loops. Nothing is stored
//! and nothing about writing one changes.

/// The parts a query can ask for, as `part:<name>`.
pub(super) const PARTS: [&str; 5] = ["done", "decided", "next", "blocked", "loops"];

/// The heading words that mean each part, lower case.
const HEADINGS: [(&str, &str); 9] = [
    ("flynn decided", "decided"),
    ("open loops", "loops"),
    ("blockers", "blocked"),
    ("decisions", "decided"),
    ("decided", "decided"),
    ("blocked", "blocked"),
    ("loops", "loops"),
    ("done", "done"),
    ("next", "next"),
];

/// The part a heading's words name: they begin with a part's word, and what
/// follows it is nothing, a bracket or colon, or words such as "since 13:40".
fn named(words: &str) -> Option<&'static str> {
    let words = words.trim().to_lowercase();
    HEADINGS.iter().find_map(|(head, part)| {
        let rest = words.strip_prefix(head)?;
        (!rest.starts_with(|c: char| c.is_alphanumeric())).then_some(*part)
    })
}

/// A line that is a heading, as `(its words, the text after it on the same
/// line)`: `## Next`, `**Done since 13:40**`, `**Loops**: open`, or a part's
/// word and a colon, `Blocked: the runner`.
fn heading(line: &str) -> Option<(&str, &str)> {
    if let Some(rest) = line.strip_prefix('#') {
        return Some((rest.trim_start_matches('#').trim(), ""));
    }
    if let Some(rest) = line.strip_prefix("**") {
        let (words, after) = rest.split_once("**")?;
        return Some((words, after.trim_start_matches([':', ' '])));
    }
    let (words, after) = line.split_once(':')?;
    let exact = HEADINGS
        .iter()
        .any(|(head, _)| words.eq_ignore_ascii_case(head));
    exact.then_some((words, after.trim_start()))
}

/// The text of `part` in `body`: what stands under each heading that names
/// it, to the next heading. `None` when no heading names it, which is not
/// the same as a part with nothing in it.
pub(super) fn part_of(body: &str, part: &str) -> Option<String> {
    let mut found = false;
    let mut inside = false;
    let mut out: Vec<&str> = Vec::new();
    for line in body.lines() {
        match heading(line) {
            Some((words, after)) => {
                inside = named(words) == Some(part);
                found |= inside;
                if inside && !after.is_empty() {
                    out.push(after);
                }
            }
            None if inside => out.push(line),
            None => {}
        }
    }
    found.then(|| out.join("\n").trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = "Epic.\n\n**Done since 13:40**\n- a\n- **not a heading**\n\n\
        **Flynn decided (his words)**\n- b\n**Sent back**\n- c\n## Next\n- d\n\
        Blockers: e\n**Loops**: f\n**Held for Flynn's yes**\n- g\n**Done and live**\n- h";

    #[test]
    fn each_part_is_what_stands_under_its_headings() {
        let of = |p| part_of(BODY, p);
        assert_eq!(of("done").unwrap(), "- a\n- **not a heading**\n\n- h");
        assert_eq!(of("decided").unwrap(), "- b");
        assert_eq!(of("next").unwrap(), "- d");
        assert_eq!(of("blocked").unwrap(), "e");
        assert_eq!(of("loops").unwrap(), "f");
    }

    #[test]
    fn no_heading_is_not_an_empty_part() {
        assert_eq!(part_of("Nothing is blocked.", "blocked"), None);
        assert_eq!(part_of("**Nextcloud**\n- x", "next"), None);
        assert_eq!(
            part_of("**Blocked**\n**Next**", "blocked").as_deref(),
            Some("")
        );
    }
}
