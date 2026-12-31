//! The tool-surface budget (F-023): token counts per tool from a committed
//! snapshot, the limits, and the free offline lints (description shape,
//! overlap, retrieval). CI never calls an API; `tool-budget refresh` (a dev
//! binary) rebuilds the snapshot with Anthropic's `count_tokens`.

use crate::tools::ToolDef;
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap};

/// Always-loaded tokens: warn above this, fail above [`ALWAYS_FAIL`].
pub const ALWAYS_WARN: u64 = 5_000;
pub const ALWAYS_FAIL: u64 = 10_000;
/// One tool, rendered as Claude sees it.
pub const TOOL_MAX: u64 = 650;
/// One tool, when the count is the offline estimate. The estimate is
/// calibrated to be at least the exact count (see [`CHARS_PER_TOKEN_X100`]),
/// so an estimate at or under TOOL_MAX cannot fail the exact cap of the refresh
/// workflow. If a calibration check ever shows an estimate below an exact
/// count, lower this margin again.
pub const TOOL_MAX_ESTIMATED: u64 = TOOL_MAX;
/// The whole catalogue.
pub const CATALOGUE_WARN: u64 = 15_000;
pub const CATALOGUE_FAIL: u64 = 25_000;
/// Server instructions, in characters (Claude Code cuts at 4,096).
pub const INSTRUCTIONS_MAX_CHARS: usize = 4_096;
/// The first sentence of a description (it carries the search words).
pub const FIRST_SENTENCE_MAX: usize = 200;
/// Two descriptions whose word sets overlap more than this are too alike.
pub const OVERLAP_MAX: f64 = 0.5;
/// Share of sample requests whose tool must land in the top 5.
pub const RETRIEVAL_MIN: f64 = 0.95;

/// Where the committed snapshot lives.
pub fn snapshot_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tool-tokens.json")
}

/// Key-sorted JSON with no spaces: the same text on every run and platform.
pub fn canon(v: &Value) -> String {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .iter()
                .map(|k| format!("{}:{}", Value::String((*k).clone()), canon(&m[*k])))
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(a) => format!("[{}]", a.iter().map(canon).collect::<Vec<_>>().join(",")),
        other => other.to_string(),
    }
}

/// One tool as Claude sees it: name, description, input schema (annotations
/// and `_meta` are not part of what the model reads).
pub fn render_tool(d: &ToolDef) -> Value {
    json!({"name": d.name, "description": d.description, "input_schema": d.schema})
}

/// The text sent to a token counter for one tool.
pub fn render_tool_text(d: &ToolDef) -> String {
    canon(&render_tool(d))
}

/// Hash of everything the budget depends on: rendered tools (in list order),
/// the always-load marks and the server instructions.
pub fn surface_hash(catalog: &[ToolDef], instructions: &str) -> String {
    let tools: Vec<Value> = catalog
        .iter()
        .map(|d| {
            let mut v = render_tool(d);
            v["always_load"] = json!(d.always_load);
            v
        })
        .collect();
    let all = canon(&json!({"instructions": instructions, "tools": tools}));
    disc_sha256::sha256(all.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Characters per real token, times 100 (integer math: the same estimate on
/// every platform). Rule: estimate >= exact count_tokens result.
///
/// Calibration data (rendered characters per exact token; "find" is the
/// tightest tool):
/// - 2026-12-06 first refresh: 2.70 brief, 2.20 find, 2.22 get, 2.43 history,
///   2.29 plan, 2.31 apply, 2.33 claim, 2.30 release, 2.23 comment.
/// - 2026-12-09 refresh run 48254443470: find exact 639, old estimate 596
///   (1304 chars at 2.19), so 2.04 chars per token.
/// - 2026-12-09 later refresh, find after a trim: exact 607, old estimate 557
///   (1219 chars), so 2.01 chars per token. The old constant (2.19) undercounted
///   by up to 9%.
///
/// The lowest ratio seen is 2.01; 1.96 leaves about 2.5% headroom. Re-derive it
/// with `tool-budget chars` and the exact counts after any refresh; the unit
/// test `estimate_is_at_least_the_exact_counts` pins the data points above.
pub const CHARS_PER_TOKEN_X100: u64 = 196;

/// The conservative offline estimate: characters / 1.96, rounded up.
pub fn estimate_tokens(s: &str) -> u64 {
    (s.chars().count() as u64 * 100).div_ceil(CHARS_PER_TOKEN_X100)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// true: counts are chars/1.96 estimates, not `count_tokens` results.
    pub estimated: bool,
    /// Free text: how the counts were made.
    pub method: String,
    pub hash: String,
    pub instructions_tokens: u64,
    /// (tool name, tokens) in list order.
    pub tools: Vec<(String, u64)>,
}

impl Snapshot {
    pub fn to_json(&self) -> String {
        let tools: Vec<Value> = self
            .tools
            .iter()
            .map(|(n, t)| json!({"name": n, "tokens": t}))
            .collect();
        let mut m = Map::new();
        m.insert("estimated".into(), json!(self.estimated));
        m.insert("method".into(), json!(self.method));
        m.insert("hash".into(), json!(self.hash));
        m.insert(
            "instructions_tokens".into(),
            json!(self.instructions_tokens),
        );
        m.insert("tools".into(), Value::Array(tools));
        let mut s = serde_json::to_string_pretty(&Value::Object(m)).unwrap_or_default();
        s.push('\n');
        s
    }

    pub fn parse(text: &str) -> Result<Snapshot, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
        let s = |k: &str| {
            v[k].as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("missing string {k}"))
        };
        let mut tools = Vec::new();
        for t in v["tools"].as_array().ok_or("missing tools")? {
            tools.push((
                t["name"].as_str().ok_or("tool without name")?.to_owned(),
                t["tokens"].as_u64().ok_or("tool without tokens")?,
            ));
        }
        Ok(Snapshot {
            estimated: v["estimated"].as_bool().ok_or("missing estimated")?,
            method: s("method")?,
            hash: s("hash")?,
            instructions_tokens: v["instructions_tokens"]
                .as_u64()
                .ok_or("missing instructions_tokens")?,
            tools,
        })
    }

    /// The offline estimate for the current surface.
    pub fn estimate(catalog: &[ToolDef], instructions: &str) -> Snapshot {
        Snapshot {
            estimated: true,
            method: "estimate: characters / 1.96, rounded up (calibrated on the 2026-12-06 and 2026-12-09 count_tokens refreshes so the estimate is at least the exact count); refresh with `cargo run -p flynnos-mcp --features dev-tools --bin tool-budget -- refresh`".into(),
            hash: surface_hash(catalog, instructions),
            instructions_tokens: estimate_tokens(instructions),
            tools: catalog
                .iter()
                .map(|d| (d.name.to_owned(), estimate_tokens(&render_tool_text(d))))
                .collect(),
        }
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    /// Server instructions plus the full definitions of the always-load tools.
    pub always_loaded: u64,
    pub catalogue: u64,
}

/// The first sentence: up to the first ". " (or the end).
pub fn first_sentence(desc: &str) -> &str {
    match desc.find(". ") {
        Some(i) => &desc[..=i],
        None => desc,
    }
}

/// Check the snapshot against the live surface and the limits.
pub fn check(catalog: &[ToolDef], instructions: &str, snap: &Snapshot) -> Report {
    let mut r = Report::default();
    if snap.hash != surface_hash(catalog, instructions) {
        r.errors.push(format!("tool-tokens.json is stale: the rendered tools or instructions changed (hash is now {}). Run `cargo run -p flynnos-mcp --features dev-tools --bin tool-budget -- refresh` (needs ANTHROPIC_API_KEY) or `-- estimate`, and commit it.", surface_hash(catalog, instructions)));
    }
    let names: Vec<&str> = catalog.iter().map(|d| d.name).collect();
    let snap_names: Vec<&str> = snap.tools.iter().map(|(n, _)| n.as_str()).collect();
    if names != snap_names {
        r.errors.push(format!(
            "snapshot tools {snap_names:?} differ from catalog {names:?}"
        ));
    }
    let tokens_of = |n: &str| snap.tools.iter().find(|(m, _)| m == n).map(|(_, t)| *t);
    r.always_loaded = snap.instructions_tokens;
    for d in catalog {
        let t = tokens_of(d.name).unwrap_or(0);
        r.catalogue += t;
        if d.always_load {
            r.always_loaded += t;
        }
        if snap.estimated {
            if t > TOOL_MAX_ESTIMATED {
                r.errors.push(format!(
                    "tool {} is {t} estimated tokens (max {TOOL_MAX_ESTIMATED} for an estimate, a margin under the exact cap {TOOL_MAX})",
                    d.name
                ));
            }
        } else if t > TOOL_MAX {
            r.errors
                .push(format!("tool {} is {t} tokens (max {TOOL_MAX})", d.name));
        }
        let first = first_sentence(&d.description);
        if first.trim().is_empty() {
            r.errors
                .push(format!("tool {} has an empty first sentence", d.name));
        } else if first.chars().count() > FIRST_SENTENCE_MAX {
            r.errors.push(format!(
                "tool {}: first sentence is {} chars (max {FIRST_SENTENCE_MAX}); put the search words first and keep it short",
                d.name,
                first.chars().count()
            ));
        }
    }
    if r.always_loaded > ALWAYS_FAIL {
        r.errors.push(format!(
            "always-loaded tokens {} > {ALWAYS_FAIL}",
            r.always_loaded
        ));
    } else if r.always_loaded > ALWAYS_WARN {
        r.warnings.push(format!(
            "always-loaded tokens {} > {ALWAYS_WARN}",
            r.always_loaded
        ));
    }
    if r.catalogue > CATALOGUE_FAIL {
        r.errors.push(format!(
            "catalogue tokens {} > {CATALOGUE_FAIL}",
            r.catalogue
        ));
    } else if r.catalogue > CATALOGUE_WARN {
        r.warnings.push(format!(
            "catalogue tokens {} > {CATALOGUE_WARN}",
            r.catalogue
        ));
    }
    let chars = instructions.chars().count();
    if chars > INSTRUCTIONS_MAX_CHARS {
        r.errors.push(format!(
            "server instructions are {chars} chars (max {INSTRUCTIONS_MAX_CHARS})"
        ));
    }
    if snap.estimated {
        r.warnings.push("snapshot is an estimate (chars/1.96), not count_tokens output; refresh it with an API key".into());
    }
    r
}

/// Light stemming: plural -s/-es, past -ed, -ing (words over 4 letters).
pub fn stem(w: &str) -> String {
    let n = w.chars().count();
    if n > 4 {
        for suf in ["ing", "ed", "es"] {
            if let Some(r) = w.strip_suffix(suf) {
                return r.to_owned();
            }
        }
    }
    if n > 3
        && !w.ends_with("ss")
        && let Some(r) = w.strip_suffix('s')
    {
        return r.to_owned();
    }
    w.to_owned()
}

/// Lowercase, stemmed words of letters and digits, at least 2 long.
pub fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 2)
        .map(stem)
        .collect()
}

pub fn jaccard(a: &str, b: &str) -> f64 {
    let a: BTreeSet<String> = words(a).into_iter().collect();
    let b: BTreeSet<String> = words(b).into_iter().collect();
    let both = a.intersection(&b).count();
    let any = a.union(&b).count();
    if any == 0 {
        0.0
    } else {
        both as f64 / any as f64
    }
}

/// Every pair whose descriptions overlap more than `max`: (a, b, score).
pub fn overlaps(catalog: &[ToolDef], max: f64) -> Vec<(String, String, f64)> {
    let mut out = Vec::new();
    for (i, a) in catalog.iter().enumerate() {
        for b in &catalog[i + 1..] {
            let j = jaccard(&a.description, &b.description);
            if j > max {
                out.push((a.name.to_owned(), b.name.to_owned(), j));
            }
        }
    }
    out
}

/// The largest pairwise overlap (for reporting).
pub fn max_overlap(catalog: &[ToolDef]) -> f64 {
    let mut m: f64 = 0.0;
    for (i, a) in catalog.iter().enumerate() {
        for b in &catalog[i + 1..] {
            m = m.max(jaccard(&a.description, &b.description));
        }
    }
    m
}

/// BM25 over tool name plus description: (tool name, score), best first.
/// A tool with score 0 shares no word with the query.
pub fn bm25_scores(catalog: &[ToolDef], query: &str) -> Vec<(String, f64)> {
    const K1: f64 = 1.5;
    const B: f64 = 0.75;
    let docs: Vec<Vec<String>> = catalog
        .iter()
        .map(|d| words(&format!("{} {}", d.name.replace('_', " "), d.description)))
        .collect();
    let n = docs.len() as f64;
    let avg = docs.iter().map(Vec::len).sum::<usize>() as f64 / n.max(1.0);
    let mut df: HashMap<&str, f64> = HashMap::new();
    for d in &docs {
        let set: BTreeSet<&str> = d.iter().map(String::as_str).collect();
        for w in set {
            *df.entry(w).or_default() += 1.0;
        }
    }
    let q = words(query);
    let mut scored: Vec<(f64, usize)> = docs
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let mut tf: HashMap<&str, f64> = HashMap::new();
            for w in d {
                *tf.entry(w.as_str()).or_default() += 1.0;
            }
            let mut s = 0.0;
            for w in &q {
                let Some(&f) = tf.get(w.as_str()) else {
                    continue;
                };
                let dfw = df[w.as_str()];
                let idf = (1.0 + (n - dfw + 0.5) / (dfw + 0.5)).ln();
                s += idf * f * (K1 + 1.0) / (f + K1 * (1.0 - B + B * d.len() as f64 / avg));
            }
            (s, i)
        })
        .collect();
    // ties keep catalog order, so the ranking is deterministic
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    scored
        .into_iter()
        .map(|(s, i)| (catalog[i].name.to_owned(), s))
        .collect()
}

/// Tool names, best first.
pub fn bm25_rank(catalog: &[ToolDef], query: &str) -> Vec<String> {
    bm25_scores(catalog, query)
        .into_iter()
        .map(|(n, _)| n)
        .collect()
}
