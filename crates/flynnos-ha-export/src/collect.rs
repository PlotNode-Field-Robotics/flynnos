//! Reading the box: systemd units through an injectable [`Runner`] (no real
//! command in tests), two small files, and the numbers flynnosd hands in
//! through [`Inputs`]. Every read is read-only.

use crate::assets::AssetFacts;
use crate::model::*;
use crate::update::{Build, UpdateInfo, rejected_in};
use recognizer::source::{Runner, StdRunner};
use std::path::PathBuf;
use std::time::Duration;

/// What only flynnosd knows. A trait so this crate has no ledger dependency
/// and tests need no store.
pub trait Inputs: Send {
    /// Sea counts from the ledger; `None` when it cannot be read.
    fn sea_counts(&self) -> Option<SeaCounts>;
    /// Pending apt upgrades (RECOGNIZER's hourly dry run).
    fn apt_pending(&self) -> Option<u32>;
    /// When the newest Sea backup file was written (epoch s).
    fn sea_backup_file_epoch(&self) -> Option<i64>;
    /// How long flynnosd has been running.
    fn uptime_s(&self) -> u64;
    /// The F-046 Up list: one entry per target (`flynnosd` fills it from the
    /// health board). Empty by default, as in tests that do not care.
    fn up_list(&self) -> Vec<UpEntry> {
        Vec::new()
    }
    /// The assets Flynn switched "show in HA" on (FT-304), already cut down
    /// to what may leave. Empty by default.
    fn assets(&self) -> Vec<AssetFacts> {
        Vec::new()
    }
    /// Whether [`Inputs::assets`] is the whole list: false when it could not
    /// be read, so that nothing is removed on its account. The service reads
    /// the ledger's view, which is replayed before anything runs, so true.
    fn assets_loaded(&self) -> bool {
        true
    }
    /// Urgent alerts raised since the last call by another part of FlynnOS
    /// (Kora's urgent incidents and silent Tentacles, FT-793), each already
    /// past its own cooldown. Taking them clears them. None by default.
    fn take_urgent(&self) -> u32 {
        0
    }
}

/// Files read from the box; overridable so tests use a scratch dir.
#[derive(Clone, Debug)]
pub struct Paths {
    /// Debian's "reboot needed" flag file.
    pub reboot_required: PathBuf,
    /// `scripts/arcade-update.sh` writes `<sha> <build epoch>` here.
    pub update_stamp: PathBuf,
}

impl Default for Paths {
    fn default() -> Self {
        Paths {
            reboot_required: "/var/run/reboot-required".into(),
            update_stamp: "/usr/local/share/flynnos/arcade-build".into(),
        }
    }
}

pub struct Collector {
    runner: Box<dyn Runner>,
    paths: Paths,
    inputs: Box<dyn Inputs>,
    version: &'static str,
    /// The newest signed build's stamp (`[ha_export] latest_file`), if any.
    latest_file: Option<PathBuf>,
}

const PROPS: &str =
    "--property=LoadState,ActiveState,SubState,Result,ExecMainExitTimestamp,TriggeredBy";

/// Parse `systemctl show --timestamp=unix` output. A timestamp is `@<secs>`;
/// empty or `n/a` means "never".
pub fn parse_show(out: &str) -> Option<UnitShow> {
    let mut s = UnitShow::default();
    let mut seen = false;
    for line in out.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let v = v.trim();
        match k {
            "LoadState" => s.load = v.into(),
            "ActiveState" => s.active = v.into(),
            "SubState" => s.sub = v.into(),
            "Result" => s.result = v.into(),
            "ExecMainExitTimestamp" => {
                s.last_exit = v.strip_prefix('@').and_then(|n| n.parse::<i64>().ok());
            }
            "TriggeredBy" => s.triggered_by = v.into(),
            _ => continue,
        }
        seen = true;
    }
    (seen && !s.active.is_empty()).then_some(s)
}

impl Collector {
    pub fn new(inputs: Box<dyn Inputs>, version: &'static str) -> Collector {
        Collector::with(
            Box::new(StdRunner {
                timeout: Duration::from_secs(3),
            }),
            Paths::default(),
            inputs,
            version,
        )
    }

    pub fn with(
        runner: Box<dyn Runner>,
        paths: Paths,
        inputs: Box<dyn Inputs>,
        version: &'static str,
    ) -> Collector {
        Collector {
            runner,
            paths,
            inputs,
            version,
            latest_file: None,
        }
    }

    /// Where the newest signed build's stamp is read from.
    pub fn with_latest_file(mut self, path: Option<PathBuf>) -> Collector {
        self.latest_file = path;
        self
    }

    /// The assets shown in HA, as [`Inputs::assets`] gives them.
    pub fn assets(&self) -> Vec<AssetFacts> {
        self.inputs.assets()
    }

    /// See [`Inputs::assets_loaded`].
    pub fn assets_loaded(&self) -> bool {
        self.inputs.assets_loaded()
    }

    /// Installed against latest build (FT-310): the installed one from the
    /// update script's stamp, the latest from `latest_file`; a build that
    /// cannot be read is unknown.
    pub fn update_info(&self) -> UpdateInfo {
        let latest = self
            .latest_file
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        UpdateInfo {
            installed: Build::read(&self.paths.update_stamp),
            latest: Build::parse(&latest),
            rejected: rejected_in(&latest),
        }
    }

    fn show(&self, unit: &str) -> Option<UnitShow> {
        let name = format!("{unit}.service");
        let out = self
            .runner
            .run("systemctl", &["show", &name, PROPS, "--timestamp=unix"])
            .ok()?;
        parse_show(&out)
    }

    /// The 30 s group.
    pub fn services(&self) -> ServicesSnapshot {
        ServicesSnapshot {
            units: SERVICES
                .iter()
                .map(|u| (*u, self.show(u).as_ref().map(ServiceState::from_show)))
                .collect(),
        }
    }

    /// The Up list, as [`Inputs::up_list`] gives it.
    pub fn up_list(&self) -> Vec<UpEntry> {
        self.inputs.up_list()
    }

    /// The 60 s group.
    /// Urgent alerts waiting to go out (see [`Inputs::take_urgent`]).
    pub fn take_urgent(&self) -> u32 {
        self.inputs.take_urgent()
    }

    pub fn status(&self) -> StatusSnapshot {
        let [(_, sea_unit), (_, vw_unit)] = BACKUPS else {
            unreachable!("two backup jobs")
        };
        let sea_show = self.show(sea_unit);
        let vw_show = self.show(vw_unit);
        let (last_update, build) = self.update_stamp();
        StatusSnapshot {
            version: self.version,
            build,
            uptime_s: self.inputs.uptime_s(),
            sea: self.inputs.sea_counts(),
            sea_backup: BackupReport::from_show(
                sea_show.as_ref(),
                self.inputs.sea_backup_file_epoch(),
            ),
            vaultwarden_backup: BackupReport::from_show(vw_show.as_ref(), None),
            apt_upgrades: self.inputs.apt_pending(),
            reboot_required: Some(self.paths.reboot_required.exists()),
            last_update,
            up: self.inputs.up_list(),
        }
    }

    /// `(build epoch, short sha)` from the stamp the update script leaves.
    fn update_stamp(&self) -> (Option<i64>, Option<String>) {
        let Ok(text) = std::fs::read_to_string(&self.paths.update_stamp) else {
            return (None, None);
        };
        parse_stamp(&text)
    }
}

/// `<sha> <epoch>`: the epoch, and the first seven hex digits of the sha.
pub fn parse_stamp(text: &str) -> (Option<i64>, Option<String>) {
    let mut it = text.split_whitespace();
    let sha = it
        .next()
        .filter(|s| s.len() >= 7 && s.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|s| s[..7].to_string());
    let epoch = it.next().and_then(|n| n.parse::<i64>().ok());
    (epoch, sha)
}

#[cfg(test)]
mod tests {
    use super::*;
    use recognizer::source::RunError;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    /// Answers `systemctl show <unit>` from a table; records every command.
    pub(crate) struct Table {
        pub answers: BTreeMap<String, Result<String, RunError>>,
        pub log: std::sync::Arc<Mutex<Vec<String>>>,
    }

    impl Runner for Table {
        fn run(&self, program: &str, args: &[&str]) -> Result<String, RunError> {
            self.log
                .lock()
                .unwrap()
                .push(format!("{program} {}", args.join(" ")));
            assert_eq!(program, "systemctl", "only systemctl is ever run");
            assert_eq!(args[0], "show", "read-only: show, never start/stop/restart");
            self.answers
                .get(args[1])
                .cloned()
                .unwrap_or(Err(RunError::NotFound))
        }
    }

    struct Fixed;
    impl Inputs for Fixed {
        fn sea_counts(&self) -> Option<SeaCounts> {
            Some(SeaCounts {
                open: 5,
                ..SeaCounts::default()
            })
        }
        fn apt_pending(&self) -> Option<u32> {
            Some(7)
        }
        fn sea_backup_file_epoch(&self) -> Option<i64> {
            Some(1_700_000_000)
        }
        fn uptime_s(&self) -> u64 {
            99
        }
    }

    fn unit(active: &str, sub: &str, result: &str, exit: &str) -> String {
        format!(
            "LoadState=loaded\nActiveState={active}\nSubState={sub}\nResult={result}\nExecMainExitTimestamp={exit}\n"
        )
    }

    #[test]
    fn parses_systemctl_show() {
        let s = parse_show(&unit("inactive", "dead", "success", "@1700000123")).unwrap();
        assert_eq!(s.active, "inactive");
        assert_eq!(s.result, "success");
        assert_eq!(s.last_exit, Some(1_700_000_123));
        assert_eq!(
            parse_show(&unit("active", "running", "success", ""))
                .unwrap()
                .last_exit,
            None
        );
        assert_eq!(
            parse_show(&unit("active", "running", "success", "n/a"))
                .unwrap()
                .last_exit,
            None
        );
        let idle = parse_show(&format!(
            "{}TriggeredBy=flynnos-preview.socket\n",
            unit("inactive", "dead", "success", "")
        ))
        .unwrap();
        assert_eq!(idle.triggered_by, "flynnos-preview.socket");
        assert!(!ServiceState::from_show(&idle).problem);
        assert_eq!(parse_show(""), None);
        assert_eq!(parse_show("garbage"), None);
    }

    #[test]
    fn stamp() {
        assert_eq!(
            parse_stamp("0123456789abcdef 1699000000\n"),
            (Some(1_699_000_000), Some("0123456".into()))
        );
        assert_eq!(parse_stamp(""), (None, None));
        assert_eq!(parse_stamp("not-a-sha 12"), (Some(12), None));
    }

    fn collector(answers: &[(&str, Result<String, RunError>)], dir: &std::path::Path) -> Collector {
        Collector::with(
            Box::new(Table {
                answers: answers
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.clone()))
                    .collect(),
                log: Default::default(),
            }),
            Paths {
                reboot_required: dir.join("reboot-required"),
                update_stamp: dir.join("arcade-build"),
            },
            Box::new(Fixed),
            "0.1.0",
        )
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ha-export-c-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn services_and_status_from_fakes() {
        let d = scratch("a");
        std::fs::write(d.join("arcade-build"), "deadbeefcafe 1699000000\n").unwrap();
        std::fs::write(d.join("reboot-required"), "").unwrap();
        let c = collector(
            &[
                (
                    "flynnosd.service",
                    Ok(unit("active", "running", "success", "n/a")),
                ),
                (
                    "vaultwarden.service",
                    Ok(unit("failed", "failed", "exit-code", "@1")),
                ),
                (
                    "sea-backup.service",
                    Ok(unit("inactive", "dead", "success", "@1700000500")),
                ),
                (
                    "vaultwarden-backup.service",
                    Ok(unit("inactive", "dead", "exit-code", "@1700000600")),
                ),
            ],
            &d,
        );
        let sv = c.services();
        assert_eq!(sv.units.len(), SERVICES.len());
        let by = |n: &str| sv.units.iter().find(|(u, _)| *u == n).unwrap().1.clone();
        assert!(!by("flynnosd").unwrap().problem);
        assert!(by("vaultwarden").unwrap().problem);
        assert_eq!(
            by("caddy"),
            None,
            "systemd could not be asked: unknown, not a guess"
        );

        let st = c.status();
        assert_eq!(st.version, "0.1.0");
        assert_eq!(st.uptime_s, 99);
        assert_eq!(st.sea.unwrap().open, 5);
        assert_eq!(st.apt_upgrades, Some(7));
        assert_eq!(st.reboot_required, Some(true));
        assert_eq!(st.last_update, Some(1_699_000_000));
        assert_eq!(st.build.as_deref(), Some("deadbee"));
        assert_eq!(st.sea_backup.result, BackupResult::Ok);
        // newer of the unit's exit and the file's time
        assert_eq!(st.sea_backup.last_success, Some(1_700_000_500));
        assert_eq!(st.vaultwarden_backup.result, BackupResult::Failed);
        assert_eq!(st.vaultwarden_backup.last_success, None);
        assert!(st.up.is_empty(), "this fake supplies no Up list");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn missing_files_are_unknown_or_false() {
        let d = scratch("b");
        let st = collector(&[], &d).status();
        assert_eq!(st.reboot_required, Some(false));
        assert_eq!(st.last_update, None);
        assert_eq!(st.build, None);
        assert_eq!(st.sea_backup.result, BackupResult::Unknown);
        // the file still tells the Sea backup's last success
        assert_eq!(st.sea_backup.last_success, Some(1_700_000_000));
        assert_eq!(st.vaultwarden_backup.stale(1_700_000_000), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_read_commands_are_run() {
        let d = scratch("c");
        let log = std::sync::Arc::new(Mutex::new(Vec::new()));
        let c = Collector::with(
            Box::new(Table {
                answers: BTreeMap::new(),
                log: log.clone(),
            }),
            Paths {
                reboot_required: d.join("r"),
                update_stamp: d.join("s"),
            },
            Box::new(Fixed),
            "0.1.0",
        );
        c.services();
        c.status();
        let log = log.lock().unwrap();
        assert!(!log.is_empty());
        assert!(
            log.iter().all(|l| l.starts_with("systemctl show ")),
            "{log:?}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
