//! Command-line parsing. Hand written: a few words and a few flags.

use flynnos_platform::Overrides;
use std::path::PathBuf;

pub const USAGE: &str = "\
flynnosd: the FlynnOS service

usage: flynnosd [flags] <command>

commands:
  run                 run the service in the foreground (what launchd/systemd start)
  install             install and start the service (launchd user agent on macOS,
                      hardened systemd unit on Linux; the latter needs root)
  uninstall           stop and remove the service (data and config are kept)
  status              service manager state plus the health endpoint; exit 3 if not running
  export <file>       copy the data dir into one verified archive (service must be stopped)
  import <file>       verify an archive and unpack it into an empty data dir
  paths               print the config file and the data, config and log dirs
  verify              custody check, read-only (safe beside the running service): re-hash the
                      whole DISC chain, check every blob the chain names against its sha256,
                      check every signed checkpoint and compare the head with every witness;
                      plain report, exit 0 ok, 1 any mismatch
  check-config        check the config file `run` would use, without starting anything;
                      prints `ok: <file>` (exit 0) or the error `run` would print (exit 1)
  grants <what>       remote MCP access (run as the service's user):
    set-pin             set or change the owner PIN typed on the consent page
    unlock              unlock the PIN and blocked sources after too many wrong tries
    list                every grant: client, label, agent, scopes, last use, expiry
    pending             consent pages waiting now (display id, time, source)
    approve <ID>        approve a waiting consent page from here (no PIN)
    revoke <grant>      revoke one grant now (or --all)
  secrets <what>      device secrets, kept on this box only (run as the service's user;
                      values are read from stdin, never from the command line):
    list                names, kinds, ages and lengths (never values)
    show-meta <name>    one secret's details (never the value)
    add <name>          store a new secret (--kind token|password|key|other)
    edit <name>         replace a value
    rotate <name>       replace a value and keep the old one masked for 7 days
                        (--generate makes a random one and prints it once)
    remove <name>       delete it
  sextant <what>      orientation (the signed anchor card; run as the service's user):
    keygen              make the card signing key in the secrets store; prints only
                        the key id and the public key (--rotate replaces an existing
                        key and keeps the old public key listed)
  owner <what>        owner-only ticket ops from this box (local root only, via sudo;
                      the running service applies them as the owner on the CLI channel):
    add-category <code> <label>   add a top-level category, e.g. saw \"S.A.W.\"
    apply <file>                  plan and apply a JSON list of ops as the owner
    backfill-status-links [apply] link old status updates to what their text names
                                  (FT-2023); counts only, unless `apply` is given
    show <id> [<path>]            print a rule or instruction, or a procedure, as it would
                                  be confirmed; a procedure: every file, digest,
                                  front-matter keys (allowed-tools flagged); with a path,
                                  that one file in full
    confirm <id> [<digest>|v:N]   confirm a proposed rule, instruction or procedure, with
                                  what `owner show` printed: v:N for a rule or
                                  instruction, the digest for a procedure
    portal-enrol-link [--recovery] [--keep-other-passkeys]
                                  print a one-time Portal enrol link (15 minutes): the first
                                  passkey; --recovery signs out every session and removes the
                                  other passkeys (add --keep-other-passkeys to only add a device)
    approval-device [<session> | clear]
                                  the Portal session that may approve power changes (the
                                  iPhone's): without an argument, list the signed-in sessions
                                  and the one bound; with a session id, bind it; `clear` unbinds
    kora [keys | accept <device> <fp> | refuse <device> <fp> | revoke <device>]
                                  Kora's Tentacle keys (FT-793): list them; accept a waiting key
                                  for a ready device record (compare the fingerprint first);
                                  refuse one; revoke a device's enrolled key
    kora [grants | grant accept <watcher> <fp> | grant refuse <watcher> <fp> | grant revoke <watcher>]
                                  watcher grants (FT-821): list them with their devices and
                                  scopes; accept or refuse a waiting one by its whole
                                  fingerprint; end a watcher's active grant
  version | help

flags:
  --config <file>     config file (default: <config dir>/flynnosd.toml; env FLYNNOS_CONFIG;
                      on Linux, if that file is missing and /etc/flynnos/flynnosd.toml
                      exists, that one is used; --config, FLYNNOS_CONFIG and
                      --config-dir turn the fallback off)
  --data-dir <dir>    data dir (env FLYNNOS_DATA_DIR; beats the config file)
  --log-dir <dir>     log dir (env FLYNNOS_LOG_DIR)
  --config-dir <dir>  config dir (env FLYNNOS_CONFIG_DIR)

install flags:   --user <name> (Linux service account, default flynnos), --no-start
export flags:    --despite-checkpoint-failure (rescue copy only: export although the signed
                 checkpoints are missing or disagree; the archive is NOT vouched for)
import flags:    --sha256 <hex> (refuse unless the archive digest matches)
secrets flags:   add: --kind <kind>; rotate: --generate
sextant flags:   keygen: --rotate
owner flags:     portal-enrol-link: --recovery, --keep-other-passkeys
grants flags:    approve: --scopes \"flynnos:read flynnos:write\", --label <name>; revoke: --all

Moving Mac to ARCADE: `flynnosd export f.flynnosx` on the Mac, copy f.flynnosx
over, `flynnosd import f.flynnosx` and `sudo flynnosd install` on ARCADE.
";

pub use crate::gem::{COMMANDS, FLAGS};

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run,
    Install {
        user: Option<String>,
        start: bool,
    },
    Uninstall,
    Status,
    Export {
        file: PathBuf,
        /// Copy although the signed checkpoints are missing or disagree.
        despite_checkpoints: bool,
    },
    Import {
        file: PathBuf,
        sha256: Option<String>,
    },
    Paths,
    CheckConfig,
    Verify,
    Grants(Grants),
    Secrets(Secrets),
    Sextant(SextantCmd),
    Owner(OwnerCmd),
    Version,
    Help,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Grants {
    SetPin,
    Unlock,
    List,
    Pending,
    Approve {
        display: String,
        scopes: Option<String>,
        label: Option<String>,
    },
    Revoke {
        id: Option<String>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Secrets {
    List,
    ShowMeta { name: String },
    Add { name: String, kind: String },
    Edit { name: String },
    Rotate { name: String, generate: bool },
    Remove { name: String },
}

#[derive(Debug, PartialEq, Eq)]
pub enum OwnerCmd {
    AddCategory {
        code: String,
        label: String,
    },
    PortalEnrolLink {
        recovery: bool,
        keep_other_passkeys: bool,
    },
    /// `owner approval-device [<session> | clear]`: show, bind or unbind.
    ApprovalDevice {
        bind: Option<String>,
        clear: bool,
    },
    Apply {
        file: PathBuf,
    },
    /// `owner backfill-status-links [apply]`: count, or make, the missing
    /// text links (FT-2023).
    BackfillStatusLinks {
        apply: bool,
    },
    Confirm {
        id: String,
        digest: Option<String>,
    },
    Show {
        id: String,
        path: Option<String>,
    },
    /// `owner kora [keys | accept DEVICE FP | refuse DEVICE FP | revoke DEVICE]`,
    /// and `owner kora [grants | grant accept|refuse WATCHER FP | grant
    /// revoke WATCHER]` (`what` is then `grants` or `grant-<verb>`).
    Kora {
        what: String,
        device: String,
        fingerprint: String,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum SextantCmd {
    Keygen { rotate: bool },
}

#[derive(Debug)]
pub struct Cli {
    pub command: Command,
    pub config: Option<PathBuf>,
    pub overrides: Overrides,
}

/// A device id or key fingerprint for `owner kora`: short, letters, digits
/// and dashes.
fn kora_arg_ok(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Parse the arguments after the program name. Flags may come before or after
/// the command.
pub fn parse(args: &[String]) -> Result<Cli, String> {
    let mut config = None;
    let mut overrides = Overrides::default();
    let mut user = None;
    let mut no_start = false;
    let mut sha256 = None;
    let mut despite_checkpoints = false;
    let mut scopes = None;
    let mut label = None;
    let mut all = false;
    let mut kind = None;
    let mut generate = false;
    let mut rotate = false;
    let mut recovery = false;
    let mut keep_other_passkeys = false;
    let mut positional: Vec<String> = Vec::new();

    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |flag: &str| -> Result<String, String> {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match a.as_str() {
            "--config" => config = Some(PathBuf::from(value("--config")?)),
            "--data-dir" => overrides.data = Some(PathBuf::from(value("--data-dir")?)),
            "--config-dir" => overrides.config = Some(PathBuf::from(value("--config-dir")?)),
            "--log-dir" => overrides.log = Some(PathBuf::from(value("--log-dir")?)),
            "--user" => user = Some(value("--user")?),
            "--sha256" => sha256 = Some(value("--sha256")?.to_ascii_lowercase()),
            "--no-start" => no_start = true,
            "--despite-checkpoint-failure" => despite_checkpoints = true,
            "--scopes" => scopes = Some(value("--scopes")?),
            "--label" => label = Some(value("--label")?),
            "--all" => all = true,
            "--kind" => kind = Some(value("--kind")?),
            "--generate" => generate = true,
            "--rotate" => rotate = true,
            "--recovery" => recovery = true,
            "--keep-other-passkeys" => keep_other_passkeys = true,
            "-h" | "--help" => positional.push("help".into()),
            "-V" | "--version" => positional.push("version".into()),
            s if s.starts_with("--") => return Err(format!("unknown flag {s}")),
            s => positional.push(s.to_string()),
        }
    }

    let mut pos = positional.into_iter();
    let name = pos.next().ok_or("missing command (try `flynnosd help`)")?;
    let rest: Vec<String> = pos.collect();
    let exactly = |n: usize, what: &str| -> Result<(), String> {
        if rest.len() == n {
            Ok(())
        } else {
            Err(format!("`{name}` takes {what}"))
        }
    };
    let flags_ok = |allowed: &[&str]| -> Result<(), String> {
        for (flag, set) in [
            ("--user", user.is_some()),
            ("--no-start", no_start),
            ("--sha256", sha256.is_some()),
            ("--despite-checkpoint-failure", despite_checkpoints),
            ("--scopes", scopes.is_some()),
            ("--label", label.is_some()),
            ("--all", all),
            ("--kind", kind.is_some()),
            ("--generate", generate),
            ("--rotate", rotate),
            ("--recovery", recovery),
            ("--keep-other-passkeys", keep_other_passkeys),
        ] {
            if set && !allowed.contains(&flag) {
                return Err(format!("{flag} does not apply to `{name}`"));
            }
        }
        Ok(())
    };
    let command = match name.as_str() {
        "run" => {
            exactly(0, "no arguments")?;
            flags_ok(&[])?;
            Command::Run
        }
        "install" => {
            exactly(0, "no arguments")?;
            flags_ok(&["--user", "--no-start"])?;
            Command::Install {
                user,
                start: !no_start,
            }
        }
        "uninstall" => {
            exactly(0, "no arguments")?;
            flags_ok(&[])?;
            Command::Uninstall
        }
        "status" => {
            exactly(0, "no arguments")?;
            flags_ok(&[])?;
            Command::Status
        }
        "paths" => {
            exactly(0, "no arguments")?;
            flags_ok(&[])?;
            Command::Paths
        }
        "check-config" => {
            exactly(0, "no arguments")?;
            flags_ok(&[])?;
            Command::CheckConfig
        }
        "verify" => {
            exactly(0, "no arguments")?;
            flags_ok(&[])?;
            Command::Verify
        }
        "export" => {
            exactly(1, "one argument: the archive file to create")?;
            flags_ok(&["--despite-checkpoint-failure"])?;
            Command::Export {
                file: PathBuf::from(&rest[0]),
                despite_checkpoints,
            }
        }
        "import" => {
            exactly(1, "one argument: the archive file to read")?;
            flags_ok(&["--sha256"])?;
            Command::Import {
                file: PathBuf::from(&rest[0]),
                sha256,
            }
        }
        "grants" => {
            let sub = rest
                .first()
                .ok_or("`grants` needs one of: set-pin, unlock, list, pending, approve, revoke")?;
            let args = &rest[1..];
            let none = |what: &str| -> Result<(), String> {
                if args.is_empty() {
                    Ok(())
                } else {
                    Err(format!("`grants {what}` takes no arguments"))
                }
            };
            match sub.as_str() {
                "set-pin" | "unlock" | "list" | "pending" => {
                    none(sub)?;
                    flags_ok(&[])?;
                    Command::Grants(match sub.as_str() {
                        "set-pin" => Grants::SetPin,
                        "unlock" => Grants::Unlock,
                        "list" => Grants::List,
                        _ => Grants::Pending,
                    })
                }
                "approve" => {
                    flags_ok(&["--scopes", "--label"])?;
                    let [display] = args else {
                        return Err(
                            "`grants approve` takes one argument: the id shown on the page".into(),
                        );
                    };
                    Command::Grants(Grants::Approve {
                        display: display.clone(),
                        scopes,
                        label,
                    })
                }
                "revoke" => {
                    flags_ok(&["--all"])?;
                    match (args, all) {
                        ([id], false) => Command::Grants(Grants::Revoke {
                            id: Some(id.clone()),
                        }),
                        ([], true) => Command::Grants(Grants::Revoke { id: None }),
                        _ => return Err("`grants revoke` takes a grant id, or --all".into()),
                    }
                }
                other => return Err(format!("unknown `grants {other}` (try `flynnosd help`)")),
            }
        }
        "secrets" => {
            let sub = rest
                .first()
                .ok_or("`secrets` needs one of: list, show-meta, add, edit, rotate, remove")?;
            let args = &rest[1..];
            let one = |what: &str| -> Result<String, String> {
                match args {
                    [n] => Ok(n.clone()),
                    _ => Err(format!(
                        "`secrets {what}` takes one argument: the secret's name"
                    )),
                }
            };
            match sub.as_str() {
                "list" => {
                    if !args.is_empty() {
                        return Err("`secrets list` takes no arguments".into());
                    }
                    flags_ok(&[])?;
                    Command::Secrets(Secrets::List)
                }
                "show-meta" => {
                    flags_ok(&[])?;
                    Command::Secrets(Secrets::ShowMeta { name: one(sub)? })
                }
                "add" => {
                    flags_ok(&["--kind"])?;
                    Command::Secrets(Secrets::Add {
                        name: one(sub)?,
                        kind: kind.clone().unwrap_or_else(|| "token".into()),
                    })
                }
                "edit" => {
                    flags_ok(&[])?;
                    Command::Secrets(Secrets::Edit { name: one(sub)? })
                }
                "rotate" => {
                    flags_ok(&["--generate"])?;
                    Command::Secrets(Secrets::Rotate {
                        name: one(sub)?,
                        generate,
                    })
                }
                "remove" => {
                    flags_ok(&[])?;
                    Command::Secrets(Secrets::Remove { name: one(sub)? })
                }
                other => return Err(format!("unknown `secrets {other}` (try `flynnosd help`)")),
            }
        }
        "sextant" => {
            let sub = rest.first().ok_or("`sextant` needs: keygen")?;
            if rest.len() > 1 {
                return Err(format!("`sextant {sub}` takes no arguments"));
            }
            match sub.as_str() {
                "keygen" => {
                    flags_ok(&["--rotate"])?;
                    Command::Sextant(SextantCmd::Keygen { rotate })
                }
                other => return Err(format!("unknown `sextant {other}` (try `flynnosd help`)")),
            }
        }
        "owner" => {
            let sub = rest.first().ok_or(
                "`owner` needs one of: add-category, apply, backfill-status-links, show, confirm, portal-enrol-link, approval-device, kora",
            )?;
            let args = &rest[1..];
            if sub == "portal-enrol-link" {
                flags_ok(&["--recovery", "--keep-other-passkeys"])?;
            } else {
                flags_ok(&[])?;
            }
            match (sub.as_str(), args) {
                ("portal-enrol-link", []) => {
                    if keep_other_passkeys && !recovery {
                        return Err("--keep-other-passkeys only applies with --recovery".into());
                    }
                    Command::Owner(OwnerCmd::PortalEnrolLink {
                        recovery,
                        keep_other_passkeys,
                    })
                }
                ("portal-enrol-link", _) => {
                    return Err("`owner portal-enrol-link` takes no arguments".into());
                }
                ("approval-device", []) => Command::Owner(OwnerCmd::ApprovalDevice {
                    bind: None,
                    clear: false,
                }),
                ("approval-device", [a]) if a == "clear" => {
                    Command::Owner(OwnerCmd::ApprovalDevice {
                        bind: None,
                        clear: true,
                    })
                }
                ("approval-device", [id])
                    if id.len() <= 64
                        && !id.is_empty()
                        && id.bytes().all(|b| b.is_ascii_alphanumeric()) =>
                {
                    Command::Owner(OwnerCmd::ApprovalDevice {
                        bind: Some(id.clone()),
                        clear: false,
                    })
                }
                ("approval-device", _) => {
                    return Err(
                        "`owner approval-device` takes nothing, a session id (from the list it prints), or `clear`"
                            .into(),
                    );
                }
                ("kora", []) => Command::Owner(OwnerCmd::Kora {
                    what: "keys".into(),
                    device: String::new(),
                    fingerprint: String::new(),
                }),
                ("kora", [w]) if w == "keys" => Command::Owner(OwnerCmd::Kora {
                    what: "keys".into(),
                    device: String::new(),
                    fingerprint: String::new(),
                }),
                ("kora", [w, dev]) if w == "revoke" && kora_arg_ok(dev) => {
                    Command::Owner(OwnerCmd::Kora {
                        what: "revoke".into(),
                        device: dev.clone(),
                        fingerprint: String::new(),
                    })
                }
                ("kora", [w, dev, fp])
                    if (w == "accept" || w == "refuse") && kora_arg_ok(dev) && kora_arg_ok(fp) =>
                {
                    Command::Owner(OwnerCmd::Kora {
                        what: w.clone(),
                        device: dev.clone(),
                        fingerprint: fp.clone(),
                    })
                }
                ("kora", [w]) if w == "grants" => Command::Owner(OwnerCmd::Kora {
                    what: "grants".into(),
                    device: String::new(),
                    fingerprint: String::new(),
                }),
                ("kora", [g, w, dev]) if g == "grant" && w == "revoke" && kora_arg_ok(dev) => {
                    Command::Owner(OwnerCmd::Kora {
                        what: "grant-revoke".into(),
                        device: dev.clone(),
                        fingerprint: String::new(),
                    })
                }
                ("kora", [g, w, dev, fp])
                    if g == "grant"
                        && (w == "accept" || w == "refuse")
                        && kora_arg_ok(dev)
                        && kora_arg_ok(fp) =>
                {
                    Command::Owner(OwnerCmd::Kora {
                        what: format!("grant-{w}"),
                        device: dev.clone(),
                        fingerprint: fp.clone(),
                    })
                }
                ("kora", _) => {
                    return Err(
                        "`owner kora` takes nothing or `keys` (list), `accept DEVICE FINGERPRINT`, `refuse DEVICE FINGERPRINT`, `revoke DEVICE`, `grants` (list), `grant accept WATCHER FINGERPRINT`, `grant refuse WATCHER FINGERPRINT` or `grant revoke WATCHER`"
                            .into(),
                    );
                }
                ("backfill-status-links", []) => {
                    Command::Owner(OwnerCmd::BackfillStatusLinks { apply: false })
                }
                ("backfill-status-links", [w]) if w == "apply" => {
                    Command::Owner(OwnerCmd::BackfillStatusLinks { apply: true })
                }
                ("backfill-status-links", _) => {
                    return Err(
                        "`owner backfill-status-links` takes nothing (count only) or `apply`"
                            .into(),
                    );
                }
                ("add-category", [code, label]) => Command::Owner(OwnerCmd::AddCategory {
                    code: code.clone(),
                    label: label.clone(),
                }),
                ("add-category", _) => {
                    return Err("`owner add-category` takes a code and a label".into());
                }
                ("apply", [file]) => Command::Owner(OwnerCmd::Apply {
                    file: PathBuf::from(file),
                }),
                ("apply", _) => {
                    return Err("`owner apply` takes one argument: the ops file".into());
                }
                ("confirm", [id]) if id.starts_with("PRC-") => {
                    return Err(
                        "`owner confirm PRC-n` needs the digest you read: run `owner show PRC-n` and copy it"
                            .into(),
                    );
                }
                ("confirm", [id]) => Command::Owner(OwnerCmd::Confirm {
                    id: id.clone(),
                    digest: None,
                }),
                ("confirm", [id, digest]) => Command::Owner(OwnerCmd::Confirm {
                    id: id.clone(),
                    digest: Some(digest.clone()),
                }),
                ("show", [id]) => Command::Owner(OwnerCmd::Show {
                    id: id.clone(),
                    path: None,
                }),
                ("show", [id, path]) => Command::Owner(OwnerCmd::Show {
                    id: id.clone(),
                    path: Some(path.clone()),
                }),
                ("show", _) => {
                    return Err(
                        "`owner show` takes an id, like PRC-3, and maybe one of its file paths"
                            .into(),
                    );
                }
                ("confirm", _) => {
                    return Err(
                        "`owner confirm` takes an id and, for a procedure, its digest".into(),
                    );
                }
                (other, _) => return Err(format!("unknown `owner {other}` (try `flynnosd help`)")),
            }
        }
        "version" => Command::Version,
        "help" => Command::Help,
        other => return Err(format!("unknown command `{other}` (try `flynnosd help`)")),
    };
    Ok(Cli {
        command,
        config,
        overrides,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<Cli, String> {
        parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn commands_and_flags_in_any_order() {
        let c = p(&["--data-dir", "/d", "run", "--config", "/c.toml"]).unwrap();
        assert_eq!(c.command, Command::Run);
        assert_eq!(c.config, Some(PathBuf::from("/c.toml")));
        assert_eq!(c.overrides.data, Some(PathBuf::from("/d")));
        assert_eq!(
            p(&["install", "--user", "svc", "--no-start"])
                .unwrap()
                .command,
            Command::Install {
                user: Some("svc".into()),
                start: false
            }
        );
        assert_eq!(
            p(&["import", "a.x", "--sha256", "ABC"]).unwrap().command,
            Command::Import {
                file: "a.x".into(),
                sha256: Some("abc".into())
            }
        );
        assert_eq!(p(&["--version"]).unwrap().command, Command::Version);
    }

    #[test]
    fn registry_lists_match_the_parser_and_usage() {
        for (name, _, _) in COMMANDS {
            let mut words: Vec<&str> = name.split(' ').collect();
            let e = p(&words).err().unwrap_or_default();
            assert!(!e.contains("unknown command"), "{name}: {e}");
            assert!(!e.contains("unknown `grants"), "{name}: {e}");
            words.truncate(1);
            assert!(USAGE.contains(words[0]), "{name} missing from USAGE");
        }
        for (f, _) in FLAGS {
            assert!(USAGE.contains(f), "{f} missing from USAGE");
            let e = p(&["run", f]).err().unwrap_or_default();
            assert!(!e.contains("unknown flag"), "{f}: {e}");
        }
        // the other way: every flag the usage text shows is listed
        for word in USAGE.split(|c: char| !(c == '-' || c.is_ascii_alphanumeric())) {
            if word.starts_with("--") && word.len() > 2 {
                assert!(
                    FLAGS.iter().any(|(f, _)| f == &word),
                    "{word} is in USAGE but not FLAGS"
                );
            }
        }
        // and every command named at the start of a usage line
        let mut in_commands = false;
        for line in USAGE.lines() {
            if line.starts_with("commands:") {
                in_commands = true;
            } else if line.is_empty() {
                in_commands = false;
            } else if in_commands && line.starts_with("  ") && !line.starts_with("   ") {
                let name = line.split_whitespace().next().unwrap_or("");
                if name == "version" {
                    continue; // "version | help": both listed
                }
                assert!(
                    COMMANDS
                        .iter()
                        .any(|(c, _, _)| *c == name || c.starts_with(&format!("{name} "))),
                    "{name} is in USAGE but not COMMANDS"
                );
            }
        }
    }

    #[test]
    fn export_ignores_checkpoint_problems_only_when_told_to() {
        for (args, want) in [
            (&["export", "a.x"][..], false),
            (&["export", "a.x", "--despite-checkpoint-failure"], true),
        ] {
            assert_eq!(
                p(args).unwrap().command,
                Command::Export {
                    file: "a.x".into(),
                    despite_checkpoints: want
                }
            );
        }
        assert!(
            p(&["import", "a.x", "--despite-checkpoint-failure"])
                .unwrap_err()
                .contains("does not apply")
        );
    }

    #[test]
    fn verify_takes_nothing() {
        assert_eq!(p(&["verify"]).unwrap().command, Command::Verify);
        assert!(p(&["verify", "x"]).unwrap_err().contains("no arguments"));
        assert!(
            p(&["verify", "--all"])
                .unwrap_err()
                .contains("does not apply")
        );
    }

    #[test]
    fn mistakes_are_explained() {
        assert!(p(&[]).unwrap_err().contains("missing command"));
        assert!(p(&["frobnicate"]).unwrap_err().contains("unknown command"));
        assert!(p(&["run", "--bogus"]).unwrap_err().contains("unknown flag"));
        assert!(p(&["export"]).unwrap_err().contains("one argument"));
        assert!(p(&["run", "extra"]).unwrap_err().contains("no arguments"));
        assert!(p(&["--config"]).unwrap_err().contains("needs a value"));
        assert!(
            p(&["run", "--no-start"])
                .unwrap_err()
                .contains("does not apply")
        );
    }

    #[test]
    fn owner_commands() {
        for (args, apply) in [(&[][..], false), (&["apply"][..], true)] {
            let mut all = vec!["owner", "backfill-status-links"];
            all.extend(args);
            assert_eq!(
                p(&all).unwrap().command,
                Command::Owner(OwnerCmd::BackfillStatusLinks { apply })
            );
        }
        assert!(p(&["owner", "backfill-status-links", "now"]).is_err());
        assert_eq!(
            p(&["owner", "add-category", "saw", "S.A.W."])
                .unwrap()
                .command,
            Command::Owner(OwnerCmd::AddCategory {
                code: "saw".into(),
                label: "S.A.W.".into()
            })
        );
        assert_eq!(
            p(&["owner", "apply", "o.json"]).unwrap().command,
            Command::Owner(OwnerCmd::Apply {
                file: "o.json".into()
            })
        );
        assert!(p(&["owner"]).is_err());
        // the Portal enrol link: first by default, recovery by flag
        assert_eq!(
            p(&["owner", "portal-enrol-link"]).unwrap().command,
            Command::Owner(OwnerCmd::PortalEnrolLink {
                recovery: false,
                keep_other_passkeys: false
            })
        );
        assert_eq!(
            p(&["owner", "portal-enrol-link", "--recovery"])
                .unwrap()
                .command,
            Command::Owner(OwnerCmd::PortalEnrolLink {
                recovery: true,
                keep_other_passkeys: false
            })
        );
        assert_eq!(
            p(&[
                "--keep-other-passkeys",
                "owner",
                "portal-enrol-link",
                "--recovery"
            ])
            .unwrap()
            .command,
            Command::Owner(OwnerCmd::PortalEnrolLink {
                recovery: true,
                keep_other_passkeys: true
            })
        );
        assert!(
            p(&["owner", "portal-enrol-link", "--keep-other-passkeys"])
                .unwrap_err()
                .contains("--recovery")
        );
        assert!(p(&["owner", "portal-enrol-link", "extra"]).is_err());
        // the approval device: list, bind, unbind
        assert_eq!(
            p(&["owner", "approval-device"]).unwrap().command,
            Command::Owner(OwnerCmd::ApprovalDevice {
                bind: None,
                clear: false
            })
        );
        assert_eq!(
            p(&["owner", "approval-device", "0a0b0c0d0e0f"])
                .unwrap()
                .command,
            Command::Owner(OwnerCmd::ApprovalDevice {
                bind: Some("0a0b0c0d0e0f".into()),
                clear: false
            })
        );
        assert_eq!(
            p(&["owner", "approval-device", "clear"]).unwrap().command,
            Command::Owner(OwnerCmd::ApprovalDevice {
                bind: None,
                clear: true
            })
        );
        assert!(p(&["owner", "approval-device", "a", "b"]).is_err());
        // Kora's Tentacle keys
        assert_eq!(
            p(&["owner", "kora", "accept", "DV-13", "0a1b2c3d"])
                .unwrap()
                .command,
            Command::Owner(OwnerCmd::Kora {
                what: "accept".into(),
                device: "DV-13".into(),
                fingerprint: "0a1b2c3d".into()
            })
        );
        assert!(matches!(
            p(&["owner", "kora"]).unwrap().command,
            Command::Owner(OwnerCmd::Kora { ref what, .. }) if what == "keys"
        ));
        assert!(p(&["owner", "kora", "accept", "DV-13"]).is_err());
        assert!(p(&["owner", "kora", "accept", "../x", "ab"]).is_err());
        assert!(p(&["owner", "kora", "wipe"]).is_err());
        // watcher grants
        assert!(matches!(
            p(&["owner", "kora", "grants"]).unwrap().command,
            Command::Owner(OwnerCmd::Kora { ref what, .. }) if what == "grants"
        ));
        assert_eq!(
            p(&[
                "owner",
                "kora",
                "grant",
                "accept",
                "DV-6",
                "0a1b2c3d4e5f6a7b"
            ])
            .unwrap()
            .command,
            Command::Owner(OwnerCmd::Kora {
                what: "grant-accept".into(),
                device: "DV-6".into(),
                fingerprint: "0a1b2c3d4e5f6a7b".into()
            })
        );
        assert!(matches!(
            p(&["owner", "kora", "grant", "revoke", "DV-6"]).unwrap().command,
            Command::Owner(OwnerCmd::Kora { ref what, .. }) if what == "grant-revoke"
        ));
        assert!(p(&["owner", "kora", "grant", "accept", "DV-6"]).is_err());
        assert!(p(&["owner", "kora", "grant", "wipe", "DV-6", "ab"]).is_err());
        assert!(p(&["owner", "kora", "grant", "accept", "../x", "ab"]).is_err());
        assert!(p(&["owner", "approval-device", "../x"]).is_err());
        assert!(p(&["owner", "approval-device", "--recovery"]).is_err());
        // the flags belong to that command alone
        assert!(
            p(&["owner", "apply", "o.json", "--recovery"])
                .unwrap_err()
                .contains("does not apply")
        );
        assert!(p(&["status", "--keep-other-passkeys"]).is_err());
        assert!(p(&["owner", "add-category", "x"]).is_err());
        assert!(p(&["owner", "apply"]).is_err());
        assert_eq!(
            p(&["owner", "confirm", "RL-2"]).unwrap().command,
            Command::Owner(OwnerCmd::Confirm {
                id: "RL-2".into(),
                digest: None
            })
        );
        // a procedure is confirmed only with the digest read
        assert!(
            p(&["owner", "confirm", "PRC-2"])
                .unwrap_err()
                .contains("owner show")
        );
        assert_eq!(
            p(&["owner", "show", "PRC-2"]).unwrap().command,
            Command::Owner(OwnerCmd::Show {
                id: "PRC-2".into(),
                path: None
            })
        );
        assert_eq!(
            p(&["owner", "show", "PRC-2", "references/a.md"])
                .unwrap()
                .command,
            Command::Owner(OwnerCmd::Show {
                id: "PRC-2".into(),
                path: Some("references/a.md".into())
            })
        );
        assert!(p(&["owner", "show"]).is_err());
        assert!(p(&["owner", "show", "a", "b", "c"]).is_err());
        assert_eq!(
            p(&["owner", "confirm", "PRC-2", "sha256:ab"])
                .unwrap()
                .command,
            Command::Owner(OwnerCmd::Confirm {
                id: "PRC-2".into(),
                digest: Some("sha256:ab".into())
            })
        );
        assert!(p(&["owner", "confirm"]).is_err());
        assert!(p(&["owner", "confirm", "a", "b", "c"]).is_err());
        assert!(p(&["owner", "nope"]).unwrap_err().contains("unknown"));
    }

    #[test]
    fn sextant_keygen() {
        assert_eq!(
            p(&["sextant", "keygen"]).unwrap().command,
            Command::Sextant(SextantCmd::Keygen { rotate: false })
        );
        assert_eq!(
            p(&["sextant", "keygen", "--rotate"]).unwrap().command,
            Command::Sextant(SextantCmd::Keygen { rotate: true })
        );
        assert!(p(&["sextant"]).is_err());
        assert!(p(&["sextant", "nope"]).unwrap_err().contains("unknown"));
        assert!(p(&["sextant", "keygen", "x"]).is_err());
        // --rotate belongs to keygen only
        assert!(p(&["secrets", "list", "--rotate"]).is_err());
        assert!(p(&["run", "--rotate"]).is_err());
    }

    #[test]
    fn secrets_and_ca() {
        let s = |a: &[&str]| match p(a).unwrap().command {
            Command::Secrets(s) => s,
            c => panic!("{c:?}"),
        };
        assert_eq!(s(&["secrets", "list"]), Secrets::List);
        assert_eq!(
            s(&["secrets", "add", "nuc.token", "--kind", "password"]),
            Secrets::Add {
                name: "nuc.token".into(),
                kind: "password".into()
            }
        );
        assert_eq!(
            s(&["secrets", "add", "x"]),
            Secrets::Add {
                name: "x".into(),
                kind: "token".into()
            }
        );
        assert_eq!(
            s(&["secrets", "rotate", "x", "--generate"]),
            Secrets::Rotate {
                name: "x".into(),
                generate: true
            }
        );
        assert_eq!(
            s(&["secrets", "remove", "x"]),
            Secrets::Remove { name: "x".into() }
        );
        for bad in [
            &["secrets"][..],
            &["secrets", "nope"],
            &["secrets", "list", "x"],
            &["secrets", "add"],
            &["secrets", "add", "a", "b"],
            &["secrets", "edit", "a", "--generate"],
            &["secrets", "rotate", "a", "--kind", "key"],
            &["secrets", "show-meta"],
            &["ca"],
            &["ca", "init"],
            &["grants", "list", "--kind", "x"],
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn grants() {
        let g = |a: &[&str]| match p(a).unwrap().command {
            Command::Grants(g) => g,
            other => panic!("{other:?}"),
        };
        assert_eq!(g(&["grants", "set-pin"]), Grants::SetPin);
        assert_eq!(g(&["grants", "unlock"]), Grants::Unlock);
        assert_eq!(g(&["grants", "list"]), Grants::List);
        assert_eq!(g(&["grants", "pending"]), Grants::Pending);
        assert_eq!(
            g(&[
                "grants",
                "approve",
                "K7Q-4MD",
                "--label",
                "work",
                "--scopes",
                "flynnos:read"
            ]),
            Grants::Approve {
                display: "K7Q-4MD".into(),
                scopes: Some("flynnos:read".into()),
                label: Some("work".into())
            }
        );
        assert_eq!(
            g(&["grants", "revoke", "gabc"]),
            Grants::Revoke {
                id: Some("gabc".into())
            }
        );
        assert_eq!(
            g(&["grants", "revoke", "--all"]),
            Grants::Revoke { id: None }
        );
        for bad in [
            &["grants"][..],
            &["grants", "nope"],
            &["grants", "list", "x"],
            &["grants", "approve"],
            &["grants", "revoke"],
            &["grants", "revoke", "g1", "--all"],
            &["grants", "list", "--all"],
            &["grants", "revoke", "g1", "--label", "x"],
            &["run", "--scopes", "x"],
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }
}
