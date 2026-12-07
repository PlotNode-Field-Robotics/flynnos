//! The GEM viewer's data over MCP: [`McpGem`] implements
//! [`flynnos_ui_core::gem::GemBackend`] with `get @gem` (the page list) and
//! `get @gem/<kind>/<slug>` (the pages), on a link of its own made on first
//! use, off the UI thread. Read-only: nothing here writes to ARCADE.
//!
//! Favourites are PORTAL's own, kept in `gem-favourites.txt` beside
//! `flynnos.toml` (one `kind/slug` per line): they follow the Mac, not the
//! box, and starring works with the link down.

use crate::client::{LinkError, McpClient};
use crate::config::CommandSpec;
use crate::text::clean;
use flynnos_ui_core::gem::{GemBackend, Library, PageDoc};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

const CONNECT: Duration = Duration::from_secs(20);
const CALL: Duration = Duration::from_secs(20);
/// Pages asked for per call (the server allows 50 ids).
const BATCH: usize = 40;
/// The byte budget asked of the server per call (its ceiling).
const MAX_BYTES: u64 = 200_000;
/// A sanity cap: more pages than this is not a GEM library.
const MAX_PAGES: usize = 5_000;
/// The longest favourites file read.
const MAX_FAV_BYTES: u64 = 256 * 1024;

pub const FAVOURITES_FILE: &str = "gem-favourites.txt";

/// What a placeholder page shows (its body on ARCADE is generated filler).
const STUB_BODY: &str = "Nobody has written this page yet.\n\nGEM pages are written when the thing they describe is added or changed; this one is still the generated placeholder.\n";

pub struct McpGem {
    /// `None`: PORTAL has no `[connectors.arcade]`.
    spec: Option<CommandSpec>,
    dir: Option<PathBuf>,
    job: Option<Receiver<Result<Library, String>>>,
}

impl McpGem {
    pub fn new(spec: Option<CommandSpec>, dir: Option<PathBuf>) -> McpGem {
        McpGem {
            spec,
            dir,
            job: None,
        }
    }

    fn fav_path(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(FAVOURITES_FILE))
    }
}

impl GemBackend for McpGem {
    fn load(&mut self) {
        let (tx, rx) = channel();
        self.job = Some(rx);
        let Some(spec) = self.spec.clone() else {
            let _ = tx.send(Err("no [connectors.arcade] in flynnos.toml".to_string()));
            return;
        };
        let spawned = std::thread::Builder::new()
            .name("portal-gem".into())
            .spawn({
                let tx = tx.clone();
                move || {
                    let _ = tx.send(fetch(&spec));
                }
            });
        if spawned.is_err() {
            let _ = tx.send(Err("cannot start the loader".to_string()));
        }
    }

    fn poll(&mut self) -> Option<Result<Library, String>> {
        let rx = self.job.as_ref()?;
        match rx.try_recv() {
            Ok(r) => {
                self.job = None;
                Some(r)
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.job = None;
                Some(Err("the loader stopped".to_string()))
            }
        }
    }

    fn favourites(&mut self) -> Vec<String> {
        let Some(path) = self.fav_path() else {
            return Vec::new();
        };
        let Ok(f) = std::fs::File::open(path) else {
            return Vec::new();
        };
        let mut text = String::new();
        use std::io::Read;
        let _ = f.take(MAX_FAV_BYTES).read_to_string(&mut text);
        text.lines()
            .map(str::trim)
            .filter(|l| valid_key(l))
            .map(str::to_string)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    fn save_favourites(&mut self, keys: &[String]) -> Result<(), String> {
        let path = self.fav_path().ok_or("no config folder to keep them in")?;
        let dir = path.parent().ok_or("no config folder to keep them in")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut text = String::new();
        for k in keys.iter().filter(|k| valid_key(k)) {
            text.push_str(k);
            text.push('\n');
        }
        // write beside it and rename, so a crash never leaves half a file
        // (a name of this process's own, so two PORTALs never share it)
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })
    }
}

/// `kind/slug` with nothing odd in it.
fn valid_key(k: &str) -> bool {
    let ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 200
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    k.split_once('/').is_some_and(|(a, b)| ok(a) && ok(b))
}

fn link(e: LinkError) -> String {
    e.to_string()
}

/// One `get`'s items by registry id, and the ids the server left out.
fn get(c: &mut McpClient, ids: &[String]) -> Result<(Vec<Value>, Vec<String>), String> {
    let r = c
        .call("get", json!({"ids": ids, "max_bytes": MAX_BYTES}), CALL)
        .map_err(link)?;
    let items = r["items"].as_array().cloned().unwrap_or_default();
    let omitted = r["omitted_ids"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Ok((items, omitted))
}

/// Reads the whole library over one link.
pub fn fetch(spec: &CommandSpec) -> Result<Library, String> {
    let mut c = McpClient::connect(spec, CONNECT).map_err(link)?;
    fetch_over(&mut c)
}

fn fetch_over(c: &mut McpClient) -> Result<Library, String> {
    let (items, _) = get(c, &["@gem".to_string()])?;
    let rows = items
        .first()
        .and_then(|i| i["fields"]["pages"].as_array())
        .ok_or("ARCADE has no GEM pages to read (its flynnos-mcp is older than the viewer)")?;
    if rows.len() > MAX_PAGES {
        return Err(format!("{} pages: too many to load", rows.len()));
    }
    let mut pages: Vec<PageDoc> = Vec::new();
    let mut want: Vec<(String, String, String, String)> = Vec::new(); // kind, slug, id, summary
    for r in rows {
        let (Some(kind), Some(slug)) = (r["kind"].as_str(), r["slug"].as_str()) else {
            continue;
        };
        let id = r["id"].as_str().unwrap_or(slug);
        let summary = r["summary"].as_str().unwrap_or("");
        if r["stub"].as_bool() == Some(true) {
            // nothing worth fetching: the page is generated filler
            let body = format!("# {}\n\n{STUB_BODY}", clean(id));
            pages.push(PageDoc::new(kind, slug, id, summary, &body, true));
        } else {
            want.push((kind.into(), slug.into(), id.into(), summary.into()));
        }
    }
    let mut todo: Vec<String> = want
        .iter()
        .map(|(k, s, _, _)| format!("@gem/{k}/{s}"))
        .collect();
    let mut bodies: std::collections::HashMap<String, String> = Default::default();
    while !todo.is_empty() {
        let batch: Vec<String> = todo.iter().take(BATCH).cloned().collect();
        let (items, omitted) = get(c, &batch)?;
        let mut got = 0;
        for it in &items {
            if let (Some(id), Some(body)) = (it["id"].as_str(), it["fields"]["body"].as_str()) {
                bodies.insert(id.to_string(), body.to_string());
                got += 1;
            }
        }
        // what was neither returned nor omitted does not exist on ARCADE
        let left: BTreeSet<&String> = omitted.iter().collect();
        todo.retain(|id| {
            if batch.contains(id) {
                left.contains(id)
            } else {
                true
            }
        });
        if got == 0 && !omitted.is_empty() {
            return Err("ARCADE would not send a page (over its byte budget)".to_string());
        }
    }
    for (kind, slug, id, summary) in want {
        let key = format!("@gem/{kind}/{slug}");
        if let Some(body) = bodies.get(&key) {
            pages.push(PageDoc::new(&kind, &slug, &id, &summary, body, false));
        }
    }
    Ok(Library::new(pages))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favourites_round_trip_and_ignore_junk() {
        let dir = std::env::temp_dir().join(format!("portal-gem-fav-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut g = McpGem::new(None, Some(dir.clone()));
        assert!(g.favourites().is_empty(), "no file yet");
        g.save_favourites(&[
            "mcp-tool/get".into(),
            "registry/system".into(),
            "../etc/passwd".into(),
            "no slash".into(),
        ])
        .unwrap();
        let text = std::fs::read_to_string(dir.join(FAVOURITES_FILE)).unwrap();
        assert_eq!(text, "mcp-tool/get\nregistry/system\n");
        // a hand-edited file with junk is read safely
        std::fs::write(
            dir.join(FAVOURITES_FILE),
            "mcp-tool/get\n\n  registry/system  \nx\u{1b}/y\n../a/b\nmcp-tool/get\n",
        )
        .unwrap();
        assert_eq!(g.favourites(), ["mcp-tool/get", "registry/system"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn without_a_folder_stars_stay_in_the_session() {
        let mut g = McpGem::new(None, None);
        assert!(g.favourites().is_empty());
        assert!(g.save_favourites(&["a/b".into()]).is_err());
    }

    #[test]
    fn no_connector_is_an_error_not_a_hang() {
        let mut g = McpGem::new(None, None);
        g.load();
        let r = g.poll().expect("answers at once");
        assert!(r.unwrap_err().contains("connectors.arcade"));
        assert!(g.poll().is_none());
    }

    #[test]
    fn a_broken_program_is_an_error() {
        let mut g = McpGem::new(
            Some(CommandSpec {
                program: "/nonexistent/flynnos-mcp".into(),
                args: vec![],
            }),
            None,
        );
        g.load();
        let start = std::time::Instant::now();
        let r = loop {
            if let Some(r) = g.poll() {
                break r;
            }
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(r.is_err());
    }
}
