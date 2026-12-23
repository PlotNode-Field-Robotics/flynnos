//! The Drain log template miner (He et al., 2017), as each device runs it.
//!
//! A line is first masked (numbers, hex, UUIDs, paths and the scrubber's
//! address placeholders become `<*>`), then split into tokens. The parse
//! tree has a fixed depth: the first level is the token count, the next
//! `depth - 2` levels are the leading tokens (a token with a digit goes
//! down the `<*>` branch), and a leaf holds clusters. The line joins the
//! most similar cluster in its leaf when the similarity reaches the
//! threshold, and the positions that differ become `<*>`; otherwise it
//! starts a new cluster.
//!
//! A cluster gets its id when it is made (`t-` and the FNV-1a hash of its
//! first template text) and keeps it when the template generalises, so what
//! it names (a fingerprint, an incident, a score) stays the same thing
//! (FT-1567). No two clusters of a miner share an id. Each device keeps its
//! own [`Drain`]; it serialises with serde and loads back with the ids.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::hash;

/// The wildcard token.
pub const WILDCARD: &str = "<*>";

/// Schema version of the serialised [`Drain`] state.
pub const DRAIN_V: u32 = 1;

/// Drain settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrainConfig {
    /// Tree depth, at least 3 (root, length, then `depth - 2` token levels).
    pub depth: usize,
    /// Similarity needed to join a cluster, 0 to 1.
    pub sim_threshold: f64,
    /// Most children per tree node before new tokens go down `<*>`.
    pub max_children: usize,
    /// Most clusters kept; past this, new lines are reported but not stored.
    pub max_clusters: usize,
    /// Most tokens per line; the rest are joined into the last token.
    pub max_tokens: usize,
}

impl Default for DrainConfig {
    fn default() -> Self {
        DrainConfig {
            depth: 4,
            sim_threshold: 0.4,
            max_children: 100,
            max_clusters: 10_000,
            max_tokens: 128,
        }
    }
}

/// One learned template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cluster {
    /// The template tokens.
    pub tokens: Vec<String>,
    /// How many lines joined it.
    pub size: u64,
    /// The id it was given when it was made. Empty only in state saved
    /// before ids were kept; [`Drain::from_json`] fills it in.
    #[serde(default)]
    id: String,
}

impl Cluster {
    /// The template text.
    pub fn template(&self) -> String {
        self.tokens.join(" ")
    }

    /// The stable template id.
    pub fn id(&self) -> String {
        self.id.clone()
    }
}

/// The id for a new cluster with this template text: the text's own id, or,
/// when an earlier cluster (since generalised) already holds that one, a
/// numbered variant.
fn free_id(template: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut id = template_id(template);
    let mut n = 1u32;
    while taken(&id) {
        n += 1;
        id = hash::id("t-", &[template, &n.to_string()]);
    }
    id
}

/// The stable id of a template text.
pub fn template_id(template: &str) -> String {
    hash::id("t-", &[template])
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Node {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    children: BTreeMap<String, Node>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    clusters: Vec<usize>,
}

/// What happened to a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// It started a new template.
    New,
    /// It joined a template and made it more general (the id is unchanged).
    Updated,
    /// It joined a template unchanged.
    Unchanged,
    /// The cluster limit was reached; the line's own masked text is the
    /// template and nothing was stored.
    Overflow,
}

/// The result of adding a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Matched {
    /// The template id.
    pub id: String,
    /// The template text.
    pub template: String,
    /// What happened.
    pub change: Change,
}

/// A device's Drain state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Drain {
    /// Schema version, [`DRAIN_V`].
    pub v: u32,
    /// Settings.
    pub config: DrainConfig,
    root: Node,
    clusters: Vec<Cluster>,
}

impl Default for Drain {
    fn default() -> Self {
        Drain::new(DrainConfig::default())
    }
}

struct Masks {
    list: Vec<Regex>,
}

fn masks() -> &'static Masks {
    static M: OnceLock<Masks> = OnceLock::new();
    M.get_or_init(|| {
        let r = |s: &str| Regex::new(s).expect("drain mask compiles");
        Masks {
            list: vec![
                // Quoted strings (file names and arguments in quotes). A
                // single quote only opens one after a non-word character, so
                // "don't" is left alone.
                r(r#""[^"\n]*""#),
                r(r"\B'[^'\n]{0,200}'\B"),
                // A media or document path whose names hold spaces
                // (Jellyfin and ffmpeg lines). It runs at most 120 characters
                // and never crosses `;` `:` `,` `(` `)` or a quote, except a
                // "(2001)" year in a folder name, so prose between a path
                // and a later path is left alone.
                r(r#"(?i)/(?:[^\n;:,()"'<>|]|\(\d{4}\)){1,120}?\.(?:mkv|mp4|m4v|avi|mov|webm|srt|ass|nfo|mp3|flac|m4a|aac|ogg|opus|jpe?g|png|gif|webp|iso|pdf|epub|cbz|cbr|txt)\b"#),
                // Other paths that end in a file name with an extension: no
                // spaces at all.
                r(r#"(?:/[^\s/;:,()"'<>|]+)*/[^\s/;:,()"'<>|]+?\.[A-Za-z0-9]{2,5}\b"#),
                // The scrubber's numbered address placeholders.
                r(r"<ip[46]:(?:\d+|many)>"),
                // UUIDs.
                r(r"\b[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}\b"),
                // 0x hex.
                r(r"\b0x[0-9A-Fa-f]+\b"),
                // Hex ids (hashes, container ids, short ids), 8 or more.
                r(r"\b[0-9a-f]{8,}\b"),
                r(r"\b[0-9A-F]{8,}\b"),
                // IPv4 with an optional port, and plain IPv6.
                r(r"\b\d{1,3}(?:\.\d{1,3}){3}(?::\d{1,5})?\b"),
                r(r"\b(?:[0-9A-Fa-f]{1,4}:){3,7}[0-9A-Fa-f]{1,4}\b"),
                // Clock durations such as 00:01:23.45.
                r(r"\b\d{1,3}:\d{2}:\d{2}(?:[.,]\d+)?\b"),
                // Durations and sizes with a unit: 250ms, 3s, 12min, 5MB.
                r(r"\b\d+(?:\.\d+)?(?:ns|us|ms|sec|secs|min|mins|s|h|hr|d|[KkMmGgTt]i?[Bb]|[Bb])\b"),
                // File names with a media, document or archive extension.
                r(r"(?i)\b[\w@+\-.]*\w\.(?:mkv|mp4|m4v|avi|mov|webm|srt|ass|nfo|mp3|flac|m4a|aac|ogg|opus|jpe?g|png|gif|webp|iso|zip|tar|gz|xz|zst|7z|rar|pdf|txt|log|json|toml|ya?ml|csv|db|sqlite)\b"),
                // Paths with two or more parts.
                r(r"(?:/[A-Za-z0-9._@+\-]+){2,}/?"),
                // Numbers, with decimals or dotted versions.
                r(r"\b\d+(?:\.\d+)*\b"),
            ],
        }
    })
}

/// The sudo log's command text: everything after `COMMAND=` is the
/// administrator's own arguments, so it is dropped.
fn mask_sudo(line: &str) -> String {
    match line.find("COMMAND=") {
        Some(i) => format!("{}COMMAND={WILDCARD}", &line[..i]),
        None => line.to_string(),
    }
}

/// Mask the variable parts of a line.
pub fn mask(line: &str) -> String {
    let mut s = mask_sudo(line);
    for re in &masks().list {
        if re.is_match(&s) {
            s = re.replace_all(&s, WILDCARD).into_owned();
        }
    }
    s
}

fn has_digit(t: &str) -> bool {
    t.bytes().any(|b| b.is_ascii_digit())
}

impl Drain {
    /// An empty miner. The depth is raised to at least 3 and the threshold
    /// kept within 0 to 1.
    pub fn new(mut config: DrainConfig) -> Drain {
        config.depth = config.depth.max(3);
        config.sim_threshold = config.sim_threshold.clamp(0.0, 1.0);
        config.max_tokens = config.max_tokens.max(1);
        config.max_children = config.max_children.max(1);
        Drain {
            v: DRAIN_V,
            config,
            root: Node::default(),
            clusters: Vec::new(),
        }
    }

    /// Load state saved with `serde_json`. Refuses an unknown version.
    pub fn from_json(s: &str) -> Result<Drain, crate::Error> {
        let mut d: Drain =
            serde_json::from_str(s).map_err(|e| crate::Error::new("drain state", e.to_string()))?;
        if d.v != DRAIN_V {
            return Err(crate::Error::new(
                "drain state",
                format!("unknown version {}", d.v),
            ));
        }
        let n = d.clusters.len();
        if !d.root_ok(&d.root, n) {
            return Err(crate::Error::new(
                "drain state",
                "cluster index out of range",
            ));
        }
        d.fill_ids();
        Ok(d)
    }

    /// State saved before ids were kept: each cluster keeps the id it has
    /// reported until now (that of its current text). Saved ids are claimed
    /// first, so a repeated or missing one can never take another's.
    fn fill_ids(&mut self) {
        let mut seen = BTreeSet::new();
        let mut missing = Vec::new();
        for (i, c) in self.clusters.iter().enumerate() {
            if c.id.is_empty() || !seen.insert(c.id.clone()) {
                missing.push(i);
            }
        }
        for i in missing {
            let id = free_id(&self.clusters[i].template(), |id| seen.contains(id));
            seen.insert(id.clone());
            self.clusters[i].id = id;
        }
    }

    fn root_ok(&self, node: &Node, n: usize) -> bool {
        node.clusters.iter().all(|i| *i < n) && node.children.values().all(|c| self.root_ok(c, n))
    }

    /// Save state as JSON. An error (it should never happen) means "do not
    /// save", never an empty state.
    pub fn to_json(&self) -> Result<String, crate::Error> {
        serde_json::to_string(self)
            .map_err(|e| crate::Error::new("drain state", format!("cannot serialise: {e}")))
    }

    /// The learned clusters, oldest first.
    pub fn clusters(&self) -> &[Cluster] {
        &self.clusters
    }

    fn tokenize(&self, line: &str) -> Vec<String> {
        let masked = mask(line);
        let mut toks: Vec<String> = masked.split_whitespace().map(str::to_string).collect();
        let max = self.config.max_tokens;
        if toks.len() > max {
            let tail = toks.split_off(max - 1).join(" ");
            toks.push(tail);
        }
        toks
    }

    fn path_keys(&self, toks: &[String]) -> Vec<String> {
        let levels = self.config.depth - 2;
        let mut keys = vec![toks.len().to_string()];
        for t in toks.iter().take(levels) {
            keys.push(if has_digit(t) {
                WILDCARD.to_string()
            } else {
                t.clone()
            });
        }
        keys
    }

    fn similarity(template: &[String], toks: &[String]) -> (f64, usize) {
        if template.is_empty() {
            return (1.0, 0);
        }
        let mut same = 0usize;
        let mut params = 0usize;
        for (a, b) in template.iter().zip(toks) {
            if a == WILDCARD {
                params += 1;
            } else if a == b {
                same += 1;
            }
        }
        (same as f64 / template.len() as f64, params)
    }

    fn best_in(&self, leaf: &Node, toks: &[String]) -> Option<usize> {
        let mut best: Option<(usize, f64, usize)> = None;
        for &ci in &leaf.clusters {
            let (sim, params) = Self::similarity(&self.clusters[ci].tokens, toks);
            let better = match best {
                None => true,
                Some((_, bs, bp)) => sim > bs || (sim == bs && params > bp),
            };
            if better {
                best = Some((ci, sim, params));
            }
        }
        best.filter(|(_, sim, _)| *sim >= self.config.sim_threshold)
            .map(|(ci, _, _)| ci)
    }

    fn find_leaf(&self, keys: &[String]) -> Option<&Node> {
        let mut node = &self.root;
        for k in keys {
            node = match node.children.get(k) {
                Some(n) => n,
                None => node.children.get(WILDCARD)?,
            };
        }
        Some(node)
    }

    /// Find the template for a line without learning anything.
    pub fn match_line(&self, line: &str) -> Option<Matched> {
        let toks = self.tokenize(line);
        let keys = self.path_keys(&toks);
        let leaf = self.find_leaf(&keys)?;
        let ci = self.best_in(leaf, &toks)?;
        let c = &self.clusters[ci];
        Some(Matched {
            id: c.id(),
            template: c.template(),
            change: Change::Unchanged,
        })
    }

    /// Learn from a line and return its template.
    pub fn add(&mut self, line: &str) -> Matched {
        let toks = self.tokenize(line);
        let keys = self.path_keys(&toks);
        let max_children = self.config.max_children;
        let at_limit = self.clusters.len() >= self.config.max_clusters;

        // Walk (and grow) the tree.
        let mut chosen = Vec::with_capacity(keys.len());
        let mut node = &mut self.root;
        for k in &keys {
            let key = if node.children.contains_key(k) {
                k.clone()
            } else if node.children.len() >= max_children || at_limit {
                WILDCARD.to_string()
            } else {
                k.clone()
            };
            chosen.push(key.clone());
            node = node.children.entry(key).or_default();
        }
        let leaf_clusters = node.clusters.clone();

        // Best cluster in the leaf.
        let mut best: Option<(usize, f64, usize)> = None;
        for &ci in &leaf_clusters {
            let (sim, params) = Self::similarity(&self.clusters[ci].tokens, &toks);
            let better = match best {
                None => true,
                Some((_, bs, bp)) => sim > bs || (sim == bs && params > bp),
            };
            if better {
                best = Some((ci, sim, params));
            }
        }
        if let Some((ci, sim, _)) = best
            && sim >= self.config.sim_threshold
        {
            let c = &mut self.clusters[ci];
            c.size += 1;
            let mut changed = false;
            for (a, b) in c.tokens.iter_mut().zip(&toks) {
                if a != b && a != WILDCARD {
                    *a = WILDCARD.to_string();
                    changed = true;
                }
            }
            return Matched {
                id: c.id(),
                template: c.template(),
                change: if changed {
                    Change::Updated
                } else {
                    Change::Unchanged
                },
            };
        }

        let template = toks.join(" ");
        if at_limit {
            return Matched {
                id: template_id(&template),
                template,
                change: Change::Overflow,
            };
        }
        let ci = self.clusters.len();
        let id = free_id(&template, |id| self.clusters.iter().any(|c| c.id == id));
        self.clusters.push(Cluster {
            tokens: toks,
            size: 1,
            id: id.clone(),
        });
        // Walk the same path again to store the index (the borrow above ended).
        let mut node = &mut self.root;
        for key in chosen {
            node = node.children.entry(key).or_default();
        }
        node.clusters.push(ci);
        Matched {
            id,
            template,
            change: Change::New,
        }
    }
}
