//! One card of a dashboard at a time (FT-801): add, replace or remove a card
//! in a dashboard's config without the caller rewriting the whole of it.
//!
//! A place in a dashboard is a path like `views[0].cards[3]`,
//! `views[0].sections[1].cards[0]` or `views[media].cards[2]` (a view by its
//! `path` or `title`); a card can also be found by its title. This module
//! only changes the config value; reading and saving it, and the check that
//! nobody changed it in between, are the tool's.

use serde_json::{Map, Value, json};

/// What to do to one card.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// Put `card` at `at`: a view or section (at its end) or `...cards[N]`
    /// (before the card there; N may be the count, for the end).
    Add { card: Value, at: String },
    /// Put `card` where the found one is.
    Replace { card: Value, target: Target },
    /// Take the found card out.
    Remove { target: Target },
}

/// Which card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A path ending in `cards[N]`.
    Path(String),
    /// The one card whose `title` (or a heading card's `heading`) is this.
    Title(String),
}

/// What was done: where, and the card before and after, each in short.
#[derive(Clone, Debug, PartialEq)]
pub struct Done {
    /// `added`, `replaced` or `removed`.
    pub what: &'static str,
    /// Where, with numbers only: `views[0].cards[3]`.
    pub path: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
    /// The whole card that was replaced or removed, to put it back.
    pub old: Option<Value>,
    /// How many cards the list it is in held before and after.
    pub count_before: usize,
    pub count_after: usize,
}

/// The change `args` asks for: `{"add": card, "at": path}`,
/// `{"replace": card, "at": path | "title": t}` or
/// `{"remove": true, "at": path | "title": t}`.
pub fn parse(args: &Map<String, Value>) -> Result<Change, String> {
    let at = args.get("at").and_then(Value::as_str).map(str::trim);
    let title = args.get("title").and_then(Value::as_str).map(str::trim);
    let target = || match (at, title) {
        (Some(a), None) if !a.is_empty() => Ok(Target::Path(a.to_owned())),
        (None, Some(t)) if !t.is_empty() => Ok(Target::Title(t.to_owned())),
        _ => Err(
            "say which card: at (a path like views[0].cards[3]) or title, one of them".to_owned(),
        ),
    };
    let card = |v: &Value| {
        match v {
        Value::Object(m) if m.get("type").and_then(Value::as_str).is_some() => Ok(v.clone()),
        _ => Err("a card is an object with a type, like {\"type\":\"entities\",\"title\":\"Lights\",\"entities\":[\"light.porch\"]}".to_owned()),
    }
    };
    let asked: Vec<&str> = ["add", "replace", "remove"]
        .into_iter()
        .filter(|k| args.contains_key(*k))
        .collect();
    match asked.as_slice() {
        ["add"] => {
            let Some(a) = at.filter(|a| !a.is_empty()) else {
                return Err("add needs at: a view or section (views[0], views[0].sections[1]) or a place like views[0].cards[2]".into());
            };
            Ok(Change::Add {
                card: card(&args["add"])?,
                at: a.to_owned(),
            })
        }
        ["replace"] => Ok(Change::Replace {
            card: card(&args["replace"])?,
            target: target()?,
        }),
        ["remove"] => Ok(Change::Remove { target: target()? }),
        _ => Err(
            "args holds one of add (a card), replace (a card) or remove (true), with at or title"
                .into(),
        ),
    }
}

/// One step of a path: a list's name and which entry.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Key {
    At(usize),
    /// A view by its `path` or `title`.
    Named(String),
}

fn steps(path: &str) -> Result<Vec<(String, Key)>, String> {
    let bad = || {
        format!(
            "{path:?} is not a place in a dashboard: write it like views[0].cards[3], views[0].sections[1].cards[0] or views[media].cards[2]"
        )
    };
    let mut out = Vec::new();
    for (i, part) in path.split('.').enumerate() {
        let (name, rest) = part.split_once('[').ok_or_else(bad)?;
        let key = rest.strip_suffix(']').ok_or_else(bad)?;
        let ok_name = match i {
            0 => name == "views",
            _ => name == "cards" || name == "sections",
        };
        if !ok_name || key.is_empty() {
            return Err(bad());
        }
        let key = match key.parse::<usize>() {
            Ok(n) => Key::At(n),
            Err(_) if i == 0 => Key::Named(key.to_owned()),
            Err(_) => return Err(bad()),
        };
        out.push((name.to_owned(), key));
    }
    if out.is_empty() {
        return Err(bad());
    }
    Ok(out)
}

/// The entry `key` of the list `name` in `v`, and its number.
fn entry<'a>(
    v: &'a mut Value,
    name: &str,
    key: &Key,
    shown: &str,
) -> Result<(usize, &'a mut Value), String> {
    let Some(list) = v.get_mut(name).and_then(Value::as_array_mut) else {
        return Err(format!("{shown} has no {name}"));
    };
    let n = match key {
        Key::At(n) if *n < list.len() => *n,
        Key::At(n) => {
            return Err(format!(
                "{shown} has {} {name}, so there is no {name}[{n}]",
                list.len()
            ));
        }
        Key::Named(want) => {
            let hits: Vec<usize> = list
                .iter()
                .enumerate()
                .filter(|(_, x)| x["path"] == *want.as_str() || x["title"] == *want.as_str())
                .map(|(i, _)| i)
                .collect();
            match hits.as_slice() {
                [one] => *one,
                [] => return Err(format!("no view has the path or title {want:?}")),
                _ => {
                    return Err(format!(
                        "{} views have the path or title {want:?}: use its number",
                        hits.len()
                    ));
                }
            }
        }
    };
    Ok((n, &mut list[n]))
}

/// Walk `steps` from the config; the value there and its path in numbers.
fn walk<'a>(
    config: &'a mut Value,
    steps: &[(String, Key)],
) -> Result<(&'a mut Value, String), String> {
    let mut at = config;
    let mut shown = String::from("the dashboard");
    let mut path = String::new();
    for (name, key) in steps {
        let (n, next) = entry(at, name, key, &shown)?;
        if !path.is_empty() {
            path.push('.');
        }
        path.push_str(&format!("{name}[{n}]"));
        shown.clone_from(&path);
        at = next;
    }
    Ok((at, path))
}

/// A card in short: its type and title.
pub fn short(card: &Value) -> Value {
    let mut o = json!({"type": card["type"]});
    for k in ["title", "heading", "name", "entity"] {
        if let Some(t) = card.get(k).filter(|t| t.is_string()) {
            o[k] = t.clone();
        }
    }
    if let Some(n) = card.get("cards").and_then(Value::as_array) {
        o["cards"] = json!(n.len());
    }
    o
}

fn titled(card: &Value, t: &str) -> bool {
    card.get("title").and_then(Value::as_str) == Some(t)
        || card.get("heading").and_then(Value::as_str) == Some(t)
}

/// Every card's path whose title is `t`, in views, sections and stacks.
fn find_titled(config: &Value, t: &str) -> Vec<String> {
    fn cards(v: &Value, at: &str, t: &str, out: &mut Vec<String>) {
        for (i, c) in v
            .get("cards")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let here = format!("{at}.cards[{i}]");
            if titled(c, t) {
                out.push(here.clone());
            }
            cards(c, &here, t, out);
        }
    }
    let mut out = Vec::new();
    for (i, view) in config
        .get("views")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let at = format!("views[{i}]");
        cards(view, &at, t, &mut out);
        for (j, s) in view
            .get("sections")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            cards(s, &format!("{at}.sections[{j}]"), t, &mut out);
        }
    }
    out
}

/// The path of the one card `target` names.
fn card_path(config: &Value, target: &Target) -> Result<String, String> {
    match target {
        Target::Path(p) => Ok(p.clone()),
        Target::Title(t) => {
            let hits = find_titled(config, t);
            match hits.as_slice() {
                [one] => Ok(one.clone()),
                [] => Err(format!(
                    "no card has the title {t:?}: give at, a path like views[0].cards[3]"
                )),
                _ => Err(format!(
                    "{} cards have the title {t:?} ({}): give at instead",
                    hits.len(),
                    hits.join(", ")
                )),
            }
        }
    }
}

/// Apply `change` to `config` in place. Nothing is changed on an error.
pub fn apply(config: &mut Value, change: &Change) -> Result<Done, String> {
    if config.get("views").and_then(Value::as_array).is_none() {
        return Err("this dashboard has no views list (a strategy dashboard, or not one made in the UI): edit it as a whole".into());
    }
    match change {
        Change::Add { card, at } => {
            let mut s = steps(at)?;
            // a place in a list of cards, or the end of a view's or section's
            let place = match s.last() {
                Some((name, Key::At(n))) if name == "cards" => {
                    let n = *n;
                    s.pop();
                    Some(n)
                }
                _ => None,
            };
            let (holder, path) = walk(config, &s)?;
            if place.is_none() && holder.get("cards").is_none() && holder.get("sections").is_some()
            {
                return Err(format!(
                    "{path} is a view of sections: add to one of them, like {path}.sections[0]"
                ));
            }
            let Some(obj) = holder.as_object_mut() else {
                return Err(format!("{path} is not an object"));
            };
            let list = obj.entry("cards").or_insert_with(|| json!([]));
            let Some(list) = list.as_array_mut() else {
                return Err(format!("{path}.cards is not a list"));
            };
            let before = list.len();
            let n = place.unwrap_or(before);
            if n > before {
                return Err(format!(
                    "{path} has {before} cards, so a card goes at cards[0] to cards[{before}]"
                ));
            }
            list.insert(n, card.clone());
            Ok(Done {
                what: "added",
                path: format!("{path}.cards[{n}]"),
                before: None,
                after: Some(short(card)),
                old: None,
                count_before: before,
                count_after: before + 1,
            })
        }
        Change::Replace { target, .. } | Change::Remove { target } => {
            let p = card_path(config, target)?;
            let mut s = steps(&p)?;
            let Some((name, Key::At(n))) = s.pop() else {
                return Err(format!("{p} is not a card: a card's path ends in cards[N]"));
            };
            if name != "cards" {
                return Err(format!("{p} is not a card: a card's path ends in cards[N]"));
            }
            let (holder, path) = walk(config, &s)?;
            let Some(list) = holder.get_mut("cards").and_then(Value::as_array_mut) else {
                return Err(format!("{path} has no cards"));
            };
            let count = list.len();
            if n >= count {
                return Err(format!(
                    "{path} has {count} cards, so there is no cards[{n}]"
                ));
            }
            let at = format!("{path}.cards[{n}]");
            let whole = list[n].clone();
            let old = short(&whole);
            Ok(match change {
                Change::Replace { card, .. } => {
                    list[n] = card.clone();
                    Done {
                        what: "replaced",
                        path: at,
                        before: Some(old),
                        after: Some(short(card)),
                        old: Some(whole),
                        count_before: count,
                        count_after: count,
                    }
                }
                _ => {
                    list.remove(n);
                    Done {
                        what: "removed",
                        path: at,
                        before: Some(old),
                        after: None,
                        old: Some(whole),
                        count_before: count,
                        count_after: count - 1,
                    }
                }
            })
        }
    }
}
