//! An in-memory Codex for tests and demos. It keeps every version, as the
//! real store does. Every value is synthetic.

use super::backend::{CodexBackend, CodexError, Result};
use super::data::*;
use std::collections::BTreeMap;

/// The fake service.
#[derive(Clone, Debug, Default)]
pub struct FakeCodex {
    /// id -> every version, oldest first (the last is current).
    pub arts: BTreeMap<String, Vec<Article>>,
    pub uses: BTreeMap<String, usize>,
    pub next: u32,
    pub waiting: usize,
    /// Set to make the next call fail.
    pub fail: Option<CodexError>,
}

fn claim(mark: Mark, text: &str, applies: &str, source: &str) -> Claim {
    Claim {
        mark,
        text: text.into(),
        applies: applies.into(),
        source: source.into(),
    }
}

impl FakeCodex {
    pub fn empty() -> Self {
        FakeCodex {
            next: 1,
            ..Default::default()
        }
    }

    /// A few articles, one pinned, one disputed claim, files and links.
    pub fn sample() -> Self {
        let mut f = FakeCodex::empty();
        let mut prefs = Article {
            title: "Flynn's preferences".into(),
            kind: "note".into(),
            area: "flynnos".into(),
            why: "How Flynn wants things done.".into(),
            body: "Plain words. Small yes/no questions.\nGive a recommendation.".into(),
            tags: vec!["preferences".into()],
            pinned: true,
            favorite: true,
            ..Default::default()
        };
        f.add(&mut prefs);
        let mut man = Article {
            title: "EG4 6000XP user manual rev 2.1".into(),
            kind: "manual".into(),
            area: "solar.eg4".into(),
            why: "The maker's manual.".into(),
            body: "## 7.3 Firmware update\nHold the power button 5 seconds.".into(),
            tags: vec!["solar".into(), "eg4".into(), "manual".into()],
            files: vec![FileRef {
                name: "eg4-6000xp-manual.pdf".into(),
                lk: "LK-1".into(),
                blob: format!("blob:sha256:{}", "b".repeat(64)),
                size: 4_100_000,
                mime: "application/pdf".into(),
                versions: 1,
                caption: "rev 2.1, 84 pages".into(),
            }],
            favorite: true,
            ..Default::default()
        };
        f.add(&mut man);
        let mut job = Article {
            title: "Flash EG4 6000XP firmware".into(),
            kind: "how-to".into(),
            area: "solar.eg4".into(),
            why: "The procedure we use, with what the manual gets wrong on our unit.".into(),
            body: "1. Switch the inverter to bypass.\n2. Plug the console cable into the BMS port.\n3. Hold power 10 s until amber, then flash.".into(),
            tags: vec!["solar".into(), "firmware".into(), "inverter".into()],
            need: vec!["USB-A to RJ45 console cable".into(), "Windows laptop".into()],
            applies: "EG4 6000XP · hw rev B · fw 3.2-3.4".into(),
            claims: vec![
                claim(Mark::SourceSays, "Hold the power button 5 s.", "", "manual p. 42"),
                claim(Mark::Tested, "On hw rev B it needs 10 s.", "hw rev B", "FT-88"),
                claim(Mark::Disputed, "Release notes say 3.2 runs on rev B; our unit refused it.", "hw rev B", ""),
            ],
            files: vec![FileRef {
                name: "firmware-3.4.bin".into(),
                lk: "LK-1".into(),
                blob: format!("blob:sha256:{}", "c".repeat(64)),
                size: 4_300_000,
                mime: "application/octet-stream".into(),
                versions: 2,
                caption: String::new(),
            }],
            links: vec![
                LinkRef { target: "CDX-2".into(), title: "EG4 6000XP user manual rev 2.1".into() },
                LinkRef { target: "AS-12".into(), title: "EG4 6000XP".into() },
                LinkRef { target: "FT-88".into(), title: "flash to 3.4".into() },
            ],
            notes: "flynn: label the console cable".into(),
            ..Default::default()
        };
        f.add(&mut job);
        f.uses.insert("CDX-3".into(), 41);
        f.uses.insert("CDX-2".into(), 33);
        f
    }

    fn add(&mut self, a: &mut Article) {
        a.id = format!("CDX-{}", self.next);
        a.version = 1;
        a.updated = "updated 2h ago by claude".into();
        self.next += 1;
        self.arts.insert(a.id.clone(), vec![a.clone()]);
    }

    fn cur(&self, id: &str) -> Result<&Article> {
        self.arts
            .get(id)
            .and_then(|v| v.last())
            .ok_or_else(|| CodexError::new("not_found", format!("{id} does not exist")))
    }

    fn check(&mut self) -> Result<()> {
        match self.fail.take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    fn brief(a: &Article, note: String) -> Brief {
        Brief {
            id: a.id.clone(),
            title: a.title.clone(),
            note,
        }
    }

    fn push(&mut self, a: Article) -> u32 {
        let v = a.version;
        if let Some(h) = self.arts.get_mut(&a.id) {
            h.push(a);
        }
        v
    }
}

fn text_of(a: &Article) -> String {
    format!(
        "{} {} {} {} {} {}",
        a.title,
        a.body,
        a.notes,
        a.why,
        a.tags.join(" "),
        a.claims
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    )
    .to_lowercase()
}

impl CodexBackend for FakeCodex {
    fn landing(&mut self) -> Result<Landing> {
        self.check()?;
        let all: Vec<&Article> = self.arts.values().filter_map(|v| v.last()).collect();
        let mut index: BTreeMap<String, usize> = BTreeMap::new();
        for a in &all {
            let mut p = String::new();
            for s in a.area.split('.').filter(|s| !s.is_empty()) {
                if !p.is_empty() {
                    p.push('.');
                }
                p += s;
                *index.entry(p.clone()).or_default() += 1;
            }
        }
        let mut used: Vec<&&Article> = all.iter().collect();
        used.sort_by_key(|a| std::cmp::Reverse(self.uses.get(&a.id).copied().unwrap_or(0)));
        Ok(Landing {
            count: all.len(),
            claims: all.iter().map(|a| a.claims.len()).sum(),
            files: all.iter().map(|a| a.files.len()).sum(),
            pinned: all
                .iter()
                .filter(|a| a.pinned)
                .map(|a| Self::brief(a, String::new()))
                .collect(),
            favorites: all
                .iter()
                .filter(|a| a.favorite)
                .map(|a| Self::brief(a, String::new()))
                .collect(),
            recent: all
                .iter()
                .rev()
                .take(10)
                .map(|a| Self::brief(a, a.updated.clone()))
                .collect(),
            most_used: used
                .iter()
                .take(10)
                .map(|a| {
                    Self::brief(
                        a,
                        format!("{}×", self.uses.get(&a.id).copied().unwrap_or(0)),
                    )
                })
                .collect(),
            index: index.into_iter().collect(),
            disputed: all
                .iter()
                .flat_map(|a| {
                    a.claims
                        .iter()
                        .filter(|c| c.mark == Mark::Disputed)
                        .map(|c| (a.id.clone(), a.title.clone(), c.text.clone()))
                })
                .collect(),
            waiting_files: self.waiting,
        })
    }

    fn search(&mut self, query: &str) -> Result<Vec<Hit>> {
        self.check()?;
        let mut words = Vec::new();
        let (mut area, mut tag, mut claim) = (None, None, None);
        for w in query.split_whitespace() {
            match w.split_once(':') {
                Some(("area", v)) => area = Some(v.to_lowercase()),
                Some(("tag", v)) => tag = Some(v.to_lowercase()),
                Some(("claim", v)) => claim = Mark::parse(v),
                _ => words.push(w.to_lowercase()),
            }
        }
        Ok(self
            .arts
            .values()
            .filter_map(|v| v.last())
            .filter(|a| {
                let t = text_of(a);
                words.iter().all(|w| t.contains(w.as_str()))
                    && area
                        .as_ref()
                        .is_none_or(|x| a.area == *x || a.area.starts_with(&format!("{x}.")))
                    && tag.as_ref().is_none_or(|x| a.tags.contains(x))
                    && claim.is_none_or(|m| a.claims.iter().any(|c| c.mark == m))
            })
            .map(|a| Hit {
                id: a.id.clone(),
                title: a.title.clone(),
                kind: a.kind.clone(),
                marks: a.claims.iter().map(|c| c.mark).collect(),
                applies: a.applies.clone(),
                snippet: a.why.clone(),
                pinned: a.pinned,
            })
            .collect())
    }

    fn article(&mut self, id: &str) -> Result<Article> {
        self.check()?;
        *self.uses.entry(id.to_owned()).or_default() += 1;
        self.cur(id).cloned()
    }

    fn related(&mut self, id: &str) -> Result<Vec<Related>> {
        self.check()?;
        let me = self.cur(id)?.clone();
        Ok(self
            .arts
            .values()
            .filter_map(|v| v.last())
            .filter(|a| a.id != id)
            .filter_map(|a| {
                let shared: Vec<&String> = a.tags.iter().filter(|t| me.tags.contains(t)).collect();
                (!shared.is_empty()).then(|| Related {
                    id: a.id.clone(),
                    title: a.title.clone(),
                    why: format!(
                        "shared tags {}",
                        shared
                            .iter()
                            .map(|s| s.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                })
            })
            .collect())
    }

    fn history(&mut self, id: &str) -> Result<Vec<HistoryRow>> {
        self.check()?;
        self.cur(id)?;
        Ok(self.arts[id]
            .iter()
            .map(|a| HistoryRow {
                version: a.version,
                when: "2h ago".into(),
                by: "claude".into(),
                what: if a.version == 1 { "create" } else { "update" }.into(),
                reason: String::new(),
            })
            .collect())
    }

    fn diff(&mut self, id: &str, from: u32, to: u32) -> Result<String> {
        self.check()?;
        let h = self
            .arts
            .get(id)
            .ok_or_else(|| CodexError::new("not_found", id))?;
        let at = |v: u32| {
            h.iter()
                .find(|a| a.version == v)
                .ok_or_else(|| CodexError::new("not_found", format!("no version {v}")))
        };
        let (a, b) = (at(from)?, at(to)?);
        Ok(format!(
            "{}{}",
            a.body
                .lines()
                .map(|l| format!("-{l}\n"))
                .collect::<String>(),
            b.body
                .lines()
                .map(|l| format!("+{l}\n"))
                .collect::<String>()
        ))
    }

    fn save(&mut self, d: &Draft) -> Result<(String, u32)> {
        self.check()?;
        if d.title.trim().is_empty() {
            return Err(CodexError::new(
                "invalid_argument",
                "title must not be blank",
            ));
        }
        let mut a = match &d.id {
            Some(id) => {
                let cur = self.cur(id)?.clone();
                if Some(cur.version) != d.version {
                    return Err(CodexError::new(
                        "conflict",
                        format!("{id} is at v{} now", cur.version),
                    ));
                }
                let mut n = cur;
                n.version += 1;
                n
            }
            None => {
                let id = format!("CDX-{}", self.next);
                self.next += 1;
                self.arts.insert(id.clone(), Vec::new());
                Article {
                    id,
                    version: 1,
                    ..Default::default()
                }
            }
        };
        a.title = d.title.clone();
        a.kind = if d.kind.is_empty() {
            "note".into()
        } else {
            d.kind.clone()
        };
        a.area = d.area.clone();
        a.why = d.why.clone();
        a.tags = d.tags.clone();
        a.need = d.need.clone();
        a.applies = d.applies.clone();
        a.body = d.body.clone();
        a.notes = d.notes.clone();
        a.claims = d.claims.clone();
        a.links = d
            .links
            .iter()
            .map(|t| LinkRef {
                target: t.clone(),
                title: String::new(),
            })
            .collect();
        for f in &d.files {
            let name = f.rsplit('/').next().unwrap_or(f).to_owned();
            a.files.push(FileRef {
                lk: format!("LK-{}", a.files.len() + 10),
                name,
                blob: format!("blob:sha256:{}", "d".repeat(64)),
                size: 1000,
                mime: String::new(),
                versions: 1,
                caption: String::new(),
            });
        }
        a.updated = "updated just now by flynn".into();
        let id = a.id.clone();
        let v = self.push(a);
        Ok((id, v))
    }

    fn rollback(&mut self, id: &str, to: u32, expected: u32) -> Result<u32> {
        self.check()?;
        let cur = self.cur(id)?.clone();
        if cur.version != expected {
            return Err(CodexError::new(
                "conflict",
                format!("{id} is at v{} now", cur.version),
            ));
        }
        let old = self.arts[id]
            .iter()
            .find(|a| a.version == to)
            .cloned()
            .ok_or_else(|| CodexError::new("not_found", format!("{id} has no version {to}")))?;
        let mut n = old;
        n.version = cur.version + 1;
        Ok(self.push(n))
    }

    fn set_flag(&mut self, id: &str, flag: &str, on: bool, expected: u32) -> Result<u32> {
        self.check()?;
        let mut n = self.cur(id)?.clone();
        if n.version != expected {
            return Err(CodexError::new(
                "conflict",
                format!("{id} is at v{} now", n.version),
            ));
        }
        match flag {
            "favorite" => n.favorite = on,
            "pinned" => n.pinned = on,
            _ => return Err(CodexError::new("invalid_argument", flag)),
        }
        n.version += 1;
        Ok(self.push(n))
    }
}

impl crate::viewer::ViewSource for FakeCodex {
    fn view_open(&mut self, blob: &str) -> std::result::Result<crate::viewer::ViewDoc, String> {
        use crate::viewer::{ViewDoc, ViewFormat};
        if self
            .arts
            .values()
            .flatten()
            .any(|a| a.files.iter().any(|f| f.blob == blob))
        {
            Ok(ViewDoc {
                format: ViewFormat::Markdown,
                media: "text/plain".into(),
                size: 120,
                pages: 1,
                text: Some("# A stored file\n\nline one\nline two".into()),
                editable: true,
                note: None,
            })
        } else {
            Err(format!("{blob} is not a stored file"))
        }
    }
}
