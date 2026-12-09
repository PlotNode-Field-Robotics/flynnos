//! `flynnosd secrets …` and `flynnosd ca …`: the owner's side of device
//! credentials (docs/design/devices.md). Runs on ARCADE as the service's
//! user, against `<data dir>/secrets/`, so it works whether the service is
//! running or not. A value is read from stdin (not echoed on a terminal),
//! never taken from the command line, and printed only by `rotate
//! --generate`, once.

use crate::cli::{CaCmd, Secrets};
use crate::commands::Ctx;
use crate::devices::{open_ca, secret_paths};
use crate::grants::{Io, read_secret, wipe};
use flynnos_devices::ca::{Ca, SystemRunner};
use flynnos_devices::secrets::{Meta, SecretStore};
use std::io::IsTerminal;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn data_dir(ctx: &Ctx) -> Result<&std::path::Path, String> {
    if ctx.dirs.data.is_dir() {
        Ok(&ctx.dirs.data)
    } else {
        Err(format!(
            "no data dir at {} (config used: {}; is this the service's user and config?)",
            ctx.dirs.data.display(),
            ctx.config_file.display()
        ))
    }
}

pub fn run(ctx: &Ctx, s: &Secrets) -> Result<u8, String> {
    let stdin = std::io::stdin();
    let tty = stdin.is_terminal();
    let mut input = stdin.lock();
    let mut out = std::io::stdout();
    run_with(
        ctx,
        s,
        &mut Io {
            input: &mut input,
            out: &mut out,
            tty,
        },
        now_ms(),
    )
}

fn line(ctx: &Ctx, m: &Meta, now: i64) -> String {
    let zone = &ctx.config.time_zone;
    let age_days = (now - m.updated_ms).max(0) / 86_400_000;
    format!(
        "{}  {}  {} bytes  changed {} ({} d ago)  rotated {}x",
        m.name,
        m.kind,
        m.len,
        zone.format(m.updated_ms),
        age_days,
        m.rotations
    )
}

/// Read a new value twice-free: one line, at least what the store allows.
fn read_value(io: &mut Io<'_>, name: &str) -> Result<String, String> {
    let mut v = read_secret(io, &format!("value for {name}: "))?;
    // a PEM block is several lines (from a pipe or a file; a terminal reads
    // one line): take lines up to the END line
    if v.starts_with("-----BEGIN ") && !io.tty {
        while !v.lines().last().unwrap_or("").starts_with("-----END ") {
            let mut l = String::new();
            let n = io.input.read_line(&mut l).map_err(|e| e.to_string())?;
            if n == 0 || v.len() > 16 * 1024 {
                return Err("the key block has no END line".into());
            }
            v.push('\n');
            v.push_str(l.trim_end_matches(['\r', '\n']));
        }
    }
    if v.is_empty() {
        return Err("no value was read".into());
    }
    Ok(v)
}

pub fn run_with(ctx: &Ctx, s: &Secrets, io: &mut Io<'_>, now: i64) -> Result<u8, String> {
    let data = data_dir(ctx)?;
    let store =
        SecretStore::open_with_clock(secret_paths(data).values, std::sync::Arc::new(move || now))
            .map_err(|e| e.to_string())?;
    let w = |io: &mut Io<'_>, t: String| {
        let _ = writeln!(io.out, "{t}");
    };
    let e = |e: flynnos_devices::secrets::SecretError| e.to_string();
    match s {
        Secrets::List => {
            let all = store.list().map_err(e)?;
            if all.is_empty() {
                w(io, "no secrets".into());
            }
            for m in &all {
                w(io, line(ctx, m, now));
            }
        }
        Secrets::ShowMeta { name } => {
            let m = store.meta(name).map_err(e)?;
            w(io, line(ctx, &m, now));
        }
        Secrets::Add { name, kind } => {
            let v = read_value(io, name)?;
            let r = store.add(name, kind, &v);
            wipe(v);
            let m = r.map_err(e)?;
            w(io, format!("stored {} ({} bytes)", m.name, m.len));
        }
        Secrets::Edit { name } => {
            let v = read_value(io, name)?;
            let r = store.edit(name, &v);
            wipe(v);
            let m = r.map_err(e)?;
            w(io, format!("replaced {} ({} bytes)", m.name, m.len));
        }
        Secrets::Rotate { name, generate } => {
            let v = if *generate {
                SecretStore::generate().map_err(e)?
            } else {
                read_value(io, name)?
            };
            let r = store.rotate(name, &v);
            if *generate && r.is_ok() {
                w(io, format!("new value for {name} (shown once): {v}"));
            }
            wipe(v);
            let m = r.map_err(e)?;
            w(
                io,
                format!(
                    "rotated {} ({} bytes); the old value stays masked for 7 days",
                    m.name, m.len
                ),
            );
        }
        Secrets::Remove { name } => {
            store.remove(name).map_err(e)?;
            w(io, format!("removed {name}"));
        }
    }
    Ok(0)
}

pub fn run_ca(ctx: &Ctx, c: &CaCmd) -> Result<u8, String> {
    let data = data_dir(ctx)?;
    let paths = secret_paths(data);
    match c {
        CaCmd::Init => {
            std::fs::create_dir_all(&paths.root).map_err(|e| e.to_string())?;
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&paths.root, std::fs::Permissions::from_mode(0o700))
                    .map_err(|e| e.to_string())?;
            }
            Ca::init(&paths.ca, &SystemRunner).map_err(|e| e.to_string())?;
            let ca = open_ca_for_show(ctx, data)?;
            println!("made the SSH CA key in {}", paths.ca.display());
            println!("fingerprint: {ca}");
            println!("next: `flynnosd ca trust-bundle` prints what a device trusts");
            Ok(0)
        }
        CaCmd::Status => {
            let key = paths.ca.join("ca.pub");
            if !key.exists() {
                println!("no SSH CA yet: run `flynnosd ca init`");
                return Ok(3);
            }
            println!("fingerprint: {}", open_ca_for_show(ctx, data)?);
            println!("certs live {} minutes", 15);
            match &ctx.config.ssh.source_address {
                Some(a) => println!("source-address in every cert: {a}"),
                None => println!("source_address is not set in [ssh]: certs cannot be signed"),
            }
            Ok(0)
        }
        CaCmd::TrustBundle => {
            let ca = open_ca_for_cli(ctx, data)?;
            println!("{}", ca.public_key().map_err(|e| e.to_string())?);
            Ok(0)
        }
    }
}

/// The CA for a command that only reads its key: `[ssh]` need not be
/// complete, and no socket directory is made.
fn open_ca_for_cli(ctx: &Ctx, data: &std::path::Path) -> Result<flynnos_devices::ca::Ca, String> {
    let mut cfg = ctx.config.clone();
    if cfg.ssh.source_address.is_none() {
        cfg.ssh.source_address = Some("127.0.0.1".into());
    }
    cfg.ssh.run_dir = Some(secret_paths(data).root.join("run"));
    open_ca(&cfg, data).map_err(|e| e.to_string())
}

fn open_ca_for_show(ctx: &Ctx, data: &std::path::Path) -> Result<String, String> {
    open_ca_for_cli(ctx, data)?
        .fingerprint()
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::store::testutil::tmpdir;
    use flynnos_platform::Dirs;
    use std::os::unix::fs::PermissionsExt;

    fn ctx(name: &str) -> Ctx {
        let base = tmpdir(name);
        let data = base.join("data");
        std::fs::create_dir_all(&data).unwrap();
        Ctx {
            dirs: Dirs {
                data,
                config: base.join("config"),
                log: base.join("log"),
            },
            config_file: base.join("config/flynnosd.toml"),
            config: Config::default(),
            data_explicit: true,
        }
    }

    fn run(ctx: &Ctx, s: Secrets, input: &str, now: i64) -> (Result<u8, String>, String) {
        let mut inp = input.as_bytes();
        let mut out = Vec::new();
        let r = run_with(
            ctx,
            &s,
            &mut Io {
                input: &mut inp,
                out: &mut out,
                tty: false,
            },
            now,
        );
        (r, String::from_utf8(out).unwrap())
    }

    fn add(n: &str) -> Secrets {
        Secrets::Add {
            name: n.into(),
            kind: "token".into(),
        }
    }

    #[test]
    fn add_list_rotate_remove_and_the_value_is_never_printed() {
        let c = ctx("cli-secrets");
        let t0 = 1_800_000_000_000;
        let (r, out) = run(&c, add("nuc.token"), "swordfish-0123456789\n", t0);
        assert_eq!(r, Ok(0), "{out}");
        assert!(out.contains("stored nuc.token (20 bytes)") && !out.contains("swordfish-0123"));
        let (_, out) = run(&c, Secrets::List, "", t0 + 2 * 86_400_000);
        assert!(out.contains("nuc.token") && out.contains("2 d ago") && !out.contains("swordfish"));
        let (_, out) = run(
            &c,
            Secrets::ShowMeta {
                name: "nuc.token".into(),
            },
            "",
            t0,
        );
        assert!(out.contains("20 bytes") && !out.contains("swordfish"));
        // the files are private
        let root = secret_paths(&c.dirs.data).values;
        assert_eq!(
            std::fs::metadata(&root).unwrap().permissions().mode() & 0o777,
            0o700
        );
        // a second add of the same name, a short value and an empty one are refused
        assert!(
            run(&c, add("nuc.token"), "another-value-123\n", t0)
                .0
                .is_err()
        );
        assert!(run(&c, add("b"), "short\n", t0).0.is_err());
        assert_eq!(run(&c, add("c"), "", t0).0, Err("no value was read".into()));
        // edit and rotate
        let (r, _) = run(
            &c,
            Secrets::Edit {
                name: "nuc.token".into(),
            },
            "fresh-value-0123456\n",
            t0,
        );
        assert_eq!(r, Ok(0));
        let (r, out) = run(
            &c,
            Secrets::Rotate {
                name: "nuc.token".into(),
                generate: true,
            },
            "",
            t0,
        );
        assert_eq!(r, Ok(0));
        let shown = out
            .lines()
            .next()
            .unwrap()
            .rsplit(": ")
            .next()
            .unwrap()
            .to_owned();
        assert!(shown.len() >= 32, "{out}");
        assert!(out.contains("masked for 7 days"));
        let (_, out) = run(&c, Secrets::List, "", t0);
        assert!(out.contains("rotated 1x") && !out.contains(&shown));
        assert_eq!(
            run(
                &c,
                Secrets::Remove {
                    name: "nuc.token".into()
                },
                "",
                t0
            )
            .0,
            Ok(0)
        );
        assert!(
            run(
                &c,
                Secrets::Remove {
                    name: "nuc.token".into()
                },
                "",
                t0
            )
            .0
            .is_err()
        );
        let (_, out) = run(&c, Secrets::List, "", t0);
        assert!(out.contains("no secrets"));
        std::fs::remove_dir_all(c.dirs.data.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_pem_key_is_read_as_one_value() {
        let c = ctx("cli-pem");
        let pem = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\nQQQQ\n-----END OPENSSH PRIVATE KEY-----\n";
        let (r, out) = run(
            &c,
            Secrets::Add {
                name: "k".into(),
                kind: "key".into(),
            },
            pem,
            0,
        );
        assert_eq!(r, Ok(0), "{out}");
        let m = SecretStore::open(secret_paths(&c.dirs.data).values)
            .unwrap()
            .meta("k")
            .unwrap();
        assert_eq!(m.len, pem.trim_end().len());
        let (r, _) = run(
            &c,
            Secrets::Add {
                name: "k2".into(),
                kind: "key".into(),
            },
            "-----BEGIN X-----\nabc\n",
            0,
        );
        assert!(r.unwrap_err().contains("no END"));
        std::fs::remove_dir_all(c.dirs.data.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_missing_data_dir_is_explained() {
        let mut c = ctx("cli-secrets-nodata");
        let base = c.dirs.data.parent().unwrap().to_owned();
        c.dirs.data = base.join("nope");
        let e = run(&c, Secrets::List, "", 0).0.unwrap_err();
        assert!(e.contains("no data dir"), "{e}");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn ca_init_once_then_a_trust_bundle() {
        let c = ctx("cli-ca");
        assert_eq!(run_ca(&c, &CaCmd::Status), Ok(3));
        assert!(run_ca(&c, &CaCmd::TrustBundle).is_err());
        assert_eq!(run_ca(&c, &CaCmd::Init), Ok(0));
        assert!(
            run_ca(&c, &CaCmd::Init)
                .unwrap_err()
                .contains("already holds")
        );
        // the key is under secrets/, and so is never archived
        let key = secret_paths(&c.dirs.data).ca.join("ca");
        assert_eq!(
            std::fs::metadata(key).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(run_ca(&c, &CaCmd::TrustBundle), Ok(0));
        std::fs::remove_dir_all(c.dirs.data.parent().unwrap()).unwrap();
    }
}
