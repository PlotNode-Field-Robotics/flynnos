//! Ordered maintenance flows, such as the NUC's graceful media maintenance
//! run (design v2 section 6): quiesce in order, update, reboot if needed,
//! then bring everything back in dependency order, verifying each stage
//! before the next.
//!
//! ```text
//! [[maintenance.nuc_media.quiesce]]
//! name            = "pause torrents"
//! only_if_running = "qbittorrent"
//! steps           = ["pause_torrents:qbittorrent"]
//! verify          = "torrents_paused:qbittorrent"
//! ```
//!
//! A stage with `only_if_running` is skipped when that service was not
//! running before the run started, so a switch Flynn turned off on purpose
//! (downloads off until the media cleanup) stays off: Kora brings back only
//! what was running before. Flows hold no placeholders; every step is
//! checked against [`crate::playbook::ACTION_VERBS`] when the flow loads.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use crate::Error;
use crate::playbook::{ACTION_VERBS, CHECKS, StepTemplate, parse_step};
use crate::wire::Step;

/// One stage of a flow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stage {
    /// What the stage does, for the reader.
    pub name: String,
    /// Skip unless this service was running before the run.
    pub only_if_running: Option<String>,
    /// The steps, in order.
    pub steps: Vec<Step>,
    /// The check that must pass before the next stage.
    pub verify: Option<Step>,
}

/// A checked maintenance flow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flow {
    /// The flow's name (`[maintenance.nuc_media]` is `nuc_media`).
    pub name: String,
    /// Stop things, in order.
    pub quiesce: Vec<Stage>,
    /// Update.
    pub update: Vec<Stage>,
    /// Start things again, in dependency order.
    pub bring_back: Vec<Stage>,
}

/// A flow expanded for one run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Expanded {
    /// Every step in order, each stage followed by its `verify` step.
    pub steps: Vec<Step>,
    /// Stages skipped, and why.
    pub skipped: Vec<String>,
}

impl Flow {
    /// Expand the flow for a run, given which services were running before.
    pub fn expand(&self, was_running: &BTreeSet<String>) -> Expanded {
        let mut out = Expanded::default();
        for stage in self
            .quiesce
            .iter()
            .chain(&self.update)
            .chain(&self.bring_back)
        {
            if let Some(svc) = &stage.only_if_running
                && !was_running.contains(svc)
            {
                out.skipped.push(format!(
                    "{}: skipped, {svc} was not running before",
                    stage.name
                ));
                continue;
            }
            out.steps.extend(stage.steps.iter().cloned());
            if let Some(v) = &stage.verify {
                out.steps.push(v.clone());
            }
        }
        out
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStage {
    name: String,
    only_if_running: Option<String>,
    #[serde(default)]
    steps: Vec<String>,
    verify: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFlow {
    #[serde(default)]
    quiesce: Vec<RawStage>,
    #[serde(default)]
    update: Vec<RawStage>,
    #[serde(default)]
    bring_back: Vec<RawStage>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    #[serde(default)]
    maintenance: BTreeMap<String, RawFlow>,
}

fn concrete(t: StepTemplate, what: &str) -> Result<Step, String> {
    if t.args.iter().any(|a| a.contains('{')) {
        return Err(format!("{what} {t}: flows take no placeholders"));
    }
    if t.verb == "run_maintenance" {
        return Err(format!("{what} {t}: a flow cannot start another flow"));
    }
    Ok(Step {
        verb: t.verb,
        args: t.args,
    })
}

fn stage(r: RawStage) -> Result<Stage, String> {
    let steps = r
        .steps
        .iter()
        .map(|s| parse_step(s, ACTION_VERBS, "step").and_then(|t| concrete(t, "step")))
        .collect::<Result<Vec<_>, _>>()?;
    let verify = match r.verify {
        None => None,
        Some(v) => {
            let t = parse_step(&v, CHECKS, "verify")?;
            let mut args = vec![t.verb];
            args.extend(t.args);
            Some(concrete(
                StepTemplate {
                    verb: "verify".to_string(),
                    args,
                },
                "verify",
            )?)
        }
    };
    if steps.is_empty() && verify.is_none() {
        return Err(format!("stage {:?} does nothing", r.name));
    }
    if let Some(s) = &r.only_if_running
        && !crate::wire::safe_arg(s)
    {
        return Err(format!("stage {:?}: bad only_if_running", r.name));
    }
    Ok(Stage {
        name: r.name,
        only_if_running: r.only_if_running,
        steps,
        verify,
    })
}

/// Parse every `[maintenance.<name>]` flow in a TOML text.
pub fn parse(text: &str) -> Result<Vec<Flow>, Error> {
    let raw: RawFile = toml::from_str(text)
        .map_err(|e| Error::new("maintenance file", e.message().to_string()))?;
    raw.maintenance
        .into_iter()
        .map(|(name, r)| {
            let ctx = format!("maintenance {}", crate::wire::trunc(&name, 64));
            let conv = |v: Vec<RawStage>| {
                v.into_iter()
                    .map(stage)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|m| Error::new(ctx.clone(), m))
            };
            Ok(Flow {
                quiesce: conv(r.quiesce)?,
                update: conv(r.update)?,
                bring_back: conv(r.bring_back)?,
                name,
            })
        })
        .collect()
}
