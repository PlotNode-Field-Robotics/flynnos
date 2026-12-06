//! The `linux-host` plugin (devices.md §4.1, §6.4): typed ops on a Linux
//! machine over the system's `ssh`, with a 15-minute certificate per
//! principal. It is the base the NUC and ARCADE use, and what the later
//! plugins' ssh doors build on.
//!
//! Every op is one verb of the runner on the device (`scripts/flynnos-run`,
//! the forced command of the `-ops` and `-logs` certs). The runner allows
//! only those verbs, so a cert for one job can do nothing else, whatever the
//! client sends. A `shell` principal exists in the CA but has no op here:
//! raw commands are their own tool (a later step).
//!
//! Output is the device's own text. It comes back through the hub, which
//! masks secrets, and the kernel marks it untrusted.

use crate::ca::{CertCache, Kind};
use crate::config::DeviceConfig;
use crate::mask::Masker;
use crate::plugin::{Ctx, DevicePlugin, Door, DoorSpec, OpSpec, Outcome, Preview, Problem, Risk};
use crate::ssh::{ExecOut, SshExec, SshTarget, control_dir_fits};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

/// `plugin = "linux-host"`.
pub const KIND: &str = "linux-host";

const DOORS: &[DoorSpec] = &[DoorSpec {
    door: Door::Ssh,
    via: "ssh",
}];

/// The runner's exit status for a refused request.
const REFUSED: i32 = 64;

/// A unit name as the runner accepts it.
pub fn valid_unit(s: &str) -> bool {
    let mut c = s.chars();
    s.len() <= 64
        && c.next().is_some_and(|x| x.is_ascii_alphanumeric())
        && c.all(|x| x.is_ascii_alphanumeric() || matches!(x, '@' | '.' | '_' | '-'))
}

/// A unit `service.restart` may name: a `.service` unit and nothing else (no
/// targets, sockets, timers or mounts: a restart of `reboot.target` is not a
/// service restart). The runner on the device checks the same.
pub fn valid_service(s: &str) -> bool {
    valid_unit(s) && s.len() > ".service".len() && s.ends_with(".service")
}

/// What one op asks of the runner.
struct Plan {
    kind: Kind,
    /// The request: a verb and its words.
    words: Vec<String>,
    timeout_s: u32,
}

/// The plugin.
pub struct LinuxHost {
    certs: Arc<CertCache>,
    exec: Arc<dyn SshExec>,
    known_hosts: PathBuf,
    control_dir: PathBuf,
    ops: Vec<OpSpec>,
}

impl LinuxHost {
    /// `known_hosts` holds the hosts' keys (or the host CA line);
    /// `control_dir` is a private directory for connection sockets, short
    /// enough for a unix socket path.
    pub fn new(
        certs: Arc<CertCache>,
        exec: Arc<dyn SshExec>,
        known_hosts: PathBuf,
        control_dir: PathBuf,
    ) -> Result<LinuxHost, String> {
        if !control_dir_fits(&control_dir) {
            return Err(format!(
                "{} is too long for a connection socket path (keep it under 70 characters: set [ssh].run_dir to a shorter path, for example /run/flynnos)",
                control_dir.display()
            ));
        }
        let unit = json!({"type":"object","additionalProperties":false,"required":["unit"],
            "properties":{"unit":{"type":"string","maxLength":64}}});
        let ops = vec![
            OpSpec::new(
                "host.status",
                Door::Ssh,
                Risk::R0Read,
                "Uptime, load and systemd state",
            ),
            OpSpec::new(
                "host.disk.usage",
                Door::Ssh,
                Risk::R0Read,
                "Disk use per mount",
            ),
            OpSpec::new(
                "host.logs.tail",
                Door::Ssh,
                Risk::R0Read,
                "Last journal lines, all or one unit",
            )
            .args(json!({"type":"object","additionalProperties":false,
                    "properties":{"unit":{"type":"string","maxLength":64},
                                  "lines":{"type":"integer","minimum":1,"maximum":500}}})),
            OpSpec::new(
                "host.os.update.check",
                Door::Ssh,
                Risk::R0Read,
                "Packages that can be upgraded",
            )
            .timeout_ms(120_000),
            OpSpec::new(
                "host.service.restart",
                Door::Ssh,
                Risk::R2Service,
                "Restart one systemd unit (once per 30 s)",
            )
            .args(unit)
            .min_interval_ms(30_000)
            .timeout_ms(90_000),
            OpSpec::new(
                "host.os.update.apply",
                Door::Ssh,
                Risk::R2Service,
                "Upgrade all packages (once per minute)",
            )
            .min_interval_ms(60_000)
            .timeout_ms(900_000),
            OpSpec::new(
                "host.reboot",
                Door::Ssh,
                Risk::R2Service,
                "Reboot in a few seconds (once per 10 minutes)",
            )
            .min_interval_ms(600_000)
            .timeout_ms(30_000),
        ];
        Ok(LinuxHost {
            certs,
            exec,
            known_hosts,
            control_dir,
            ops,
        })
    }

    fn plan(op: &OpSpec, args: &Value) -> Result<Plan, Problem> {
        let w = |s: &[&str]| s.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        let unit = |args: &Value| -> Result<String, Problem> {
            let u = args["unit"].as_str().unwrap_or("");
            if valid_unit(u) {
                Ok(u.to_owned())
            } else {
                Err(Problem::new(
                    "invalid_argument",
                    "unit is a systemd unit name, like ssh.service",
                )
                .fix("letters, digits and @ . _ -, starting with a letter or digit"))
            }
        };
        Ok(match op.name.as_str() {
            "host.status" => Plan {
                kind: Kind::Ops,
                words: w(&["status"]),
                timeout_s: 30,
            },
            "host.disk.usage" => Plan {
                kind: Kind::Ops,
                words: w(&["disk.usage"]),
                timeout_s: 30,
            },
            "host.os.update.check" => Plan {
                kind: Kind::Ops,
                words: w(&["os.update.check"]),
                timeout_s: 120,
            },
            "host.service.restart" => {
                let mut words = w(&["service.restart"]);
                let u = unit(args)?;
                if !valid_service(&u) {
                    return Err(Problem::new(
                        "invalid_argument",
                        "unit is a service, like ssh.service (only *.service units can be restarted)",
                    ));
                }
                words.push(u);
                Plan {
                    kind: Kind::Ops,
                    words,
                    timeout_s: 90,
                }
            }
            "host.os.update.apply" => Plan {
                kind: Kind::Ops,
                words: w(&["os.update.apply"]),
                timeout_s: 900,
            },
            "host.reboot" => Plan {
                kind: Kind::Ops,
                words: w(&["reboot"]),
                timeout_s: 30,
            },
            "host.logs.tail" => {
                let u = match args.get("unit") {
                    None => "-".to_owned(),
                    Some(_) => unit(args)?,
                };
                let n = args["lines"].as_u64().unwrap_or(50);
                Plan {
                    kind: Kind::Logs,
                    words: vec!["logs.tail".into(), u, n.to_string()],
                    timeout_s: 30,
                }
            }
            other => {
                return Err(Problem::new(
                    "not_supported",
                    format!("{other} is not an op of linux-host"),
                ));
            }
        })
    }

    fn target(&self, cfg: &DeviceConfig) -> Result<SshTarget, Problem> {
        let s = cfg.ssh.as_ref().ok_or_else(|| {
            Problem::new("not_supported", "this device has no ssh door configured")
        })?;
        Ok(SshTarget {
            host: s.host.clone(),
            port: s.port,
            user: s.user.clone(),
            known_hosts: self.known_hosts.clone(),
            control_dir: self.control_dir.clone(),
        })
    }
}

/// The last words of device text, as one JSON string (no raw newlines or
/// quotes can end the quoting early).
fn quoted(s: &str) -> String {
    serde_json::to_string(&tail(s)).unwrap_or_default()
}

fn tail(s: &str) -> String {
    let t = s.trim();
    let n = t.chars().count();
    let skip = n.saturating_sub(300);
    t.chars().skip(skip).collect()
}

/// `key=value` lines to an object; numbers stay numbers.
pub fn parse_status(out: &str) -> Value {
    let mut m = serde_json::Map::new();
    for l in out.lines() {
        if let Some((k, v)) = l.split_once('=') {
            let val = v
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map_or_else(|| json!(v.trim()), Value::Number);
            m.insert(k.trim().to_owned(), val);
        }
    }
    Value::Object(m)
}

/// `df -Pk` to mounts (at most 64; pseudo file systems are left out).
pub fn parse_df(out: &str) -> Value {
    let mut mounts = Vec::new();
    for l in out.lines().skip(1) {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() < 6 {
            continue;
        }
        let num = |s: &str| s.parse::<u64>().ok();
        let (Some(size), Some(used), Some(avail)) = (num(f[1]), num(f[2]), num(f[3])) else {
            continue;
        };
        if size == 0 || matches!(f[0], "tmpfs" | "devtmpfs" | "overlay" | "squashfs") {
            continue;
        }
        if mounts.len() < 64 {
            mounts.push(json!({"fs": f[0], "size_kb": size, "used_kb": used, "avail_kb": avail,
                "use_pct": f[4].trim_end_matches('%').parse::<u64>().ok(), "mount": f[5..].join(" ")}));
        }
    }
    json!({"mounts": mounts})
}

/// `apt list --upgradable` to package lines.
pub fn parse_upgradable(out: &str) -> Value {
    let pk: Vec<&str> = out
        .lines()
        .filter(|l| l.contains("upgradable"))
        .map(|l| l.split('/').next().unwrap_or(l))
        .take(200)
        .collect();
    json!({"count": pk.len(), "packages": pk})
}

impl DevicePlugin for LinuxHost {
    fn kind(&self) -> &'static str {
        KIND
    }

    fn doors(&self) -> &[DoorSpec] {
        DOORS
    }

    fn ops(&self) -> &[OpSpec] {
        &self.ops
    }

    fn check_settings(&self, cfg: &DeviceConfig) -> Result<(), String> {
        if cfg.ssh.is_none() {
            return Err("linux-host needs a [device.ssh] section".into());
        }
        if cfg.native.is_some() {
            return Err("linux-host has only the ssh door; remove [device.native]".into());
        }
        match cfg.settings.keys().next() {
            Some(k) => Err(format!("linux-host has no [device.{k}] section")),
            None => Ok(()),
        }
    }

    fn preview(&self, cx: &Ctx<'_>, op: &OpSpec, args: &Value) -> Result<Preview, Problem> {
        let p = Self::plan(op, args)?;
        Ok(Preview {
            summary: format!(
                "{} on {} as {}-{}",
                p.words[0],
                cx.device.id,
                cx.device.id,
                p.kind.as_str()
            ),
            details: json!({"principal": format!("{}-{}", cx.device.id, p.kind.as_str()),
                            "request": p.words.join(" "), "timeout_s": p.timeout_s}),
        })
    }

    fn run(&self, cx: &Ctx<'_>, op: &OpSpec, args: &Value) -> Result<Outcome, Problem> {
        let p = Self::plan(op, args)?;
        let target = self.target(cx.device)?;
        let cert = self
            .certs
            .get(&cx.device.id, p.kind)
            .map_err(|e| Problem::new("unavailable", format!("no certificate: {e}")))?;
        // Everything the device printed is masked here, whole, before any cut
        // to a tail or a size: a secret split by a cut would escape the hub's
        // masker, which sees only what is left.
        let m = Masker::new(cx.creds.secret_values());
        let out: ExecOut = match self
            .exec
            .exec(&target, &cert, cx.now_ms, &p.words, p.timeout_s)
        {
            Ok(o) => o,
            Err(e) => {
                let code = if e.starts_with(crate::ssh::TIMEOUT) {
                    "timeout"
                } else {
                    "unavailable"
                };
                return Err(Problem::new(
                    code,
                    format!(
                        "ssh to {} failed: {}",
                        cx.device.id,
                        m.text(e.strip_prefix(crate::ssh::TIMEOUT).unwrap_or(&e))
                    ),
                ));
            }
        };
        let cleaned = |s: &str| {
            let t = m.text(s);
            if out.truncated {
                m.trim_partial_tail(&t)
            } else {
                t
            }
        };
        let stdout = cleaned(&out.stdout);
        let stderr = cleaned(&out.stderr);
        match out.status {
            0 => {}
            REFUSED => {
                return Err(Problem::new(
                    "invalid_argument",
                    format!(
                        "the device refused the request; it said (untrusted device text): {}",
                        quoted(&stderr)
                    ),
                ));
            }
            n => {
                return Err(Problem::new(
                    "unavailable",
                    format!(
                        "{} on {} exited {n}; it said (untrusted device text): {}",
                        p.words[0],
                        cx.device.id,
                        quoted(&stderr)
                    ),
                ));
            }
        }
        let (summary, data) = match op.name.as_str() {
            "host.status" => ("status read".to_owned(), parse_status(&stdout)),
            "host.disk.usage" => ("disk use read".to_owned(), parse_df(&stdout)),
            "host.os.update.check" => {
                let d = parse_upgradable(&stdout);
                (format!("{} package(s) can be upgraded", d["count"]), d)
            }
            "host.logs.tail" => {
                let lines: Vec<&str> = stdout.lines().collect();
                (
                    format!("{} log line(s)", lines.len()),
                    json!({"lines": lines}),
                )
            }
            _ => (
                format!("{} done", p.words[0]),
                json!({"output": tail(&stdout)}),
            ),
        };
        Ok(Outcome {
            summary,
            data,
            snapshot: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_df_and_apt_output_become_data() {
        let s = parse_status("uptime_s=120\nload1=0.5\nstate=running\n");
        assert_eq!(s["uptime_s"], 120.0);
        assert_eq!(s["state"], "running");
        let df = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 1000 400 600 40% /\ntmpfs 10 0 10 0% /run\n/dev/sdb1 500 50 450 10% /mnt/my disk\n";
        let d = parse_df(df);
        assert_eq!(d["mounts"].as_array().unwrap().len(), 2);
        assert_eq!(d["mounts"][1]["mount"], "/mnt/my disk");
        assert_eq!(d["mounts"][0]["use_pct"], 40);
        let a = parse_upgradable(
            "Listing...\ncurl/noble 8.5 amd64 [upgradable from: 8.4]\nvim/noble 9 amd64 [upgradable from: 8]\n",
        );
        assert_eq!(a["count"], 2);
        assert_eq!(a["packages"][0], "curl");
    }

    #[test]
    fn unit_names_are_the_runners_pattern() {
        for ok in ["ssh.service", "getty@tty1.service", "a", "x_y-z.1"] {
            assert!(valid_unit(ok), "{ok}");
        }
        for bad in [
            "",
            "-x",
            ".x",
            "a b",
            "a;b",
            "a/b",
            "$(id)",
            &"x".repeat(65),
        ] {
            assert!(!valid_unit(bad), "{bad}");
        }
    }
}
