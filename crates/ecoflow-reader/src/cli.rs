//! Command line parsing (no dependencies).

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub config: Option<String>,
    /// Bench use without a config file: the unit's address.
    pub host: Option<String>,
    pub port: Option<u16>,
    /// Listen, print the decoded values, exit.
    pub once: bool,
    /// Like `once`, plus one line per kind of frame with its raw payload (the
    /// payloads contain serial numbers: do not paste them anywhere public).
    pub dump: bool,
    /// `KEY=VALUE`.
    pub write: Option<String>,
    /// Actually send the write. Without it `--write` only checks and previews.
    pub yes: bool,
    pub allow_writes: bool,
    pub list_controls: bool,
    pub help: bool,
    pub version: bool,
}

pub const USAGE: &str = "\
ecoflow-reader: EcoFlow DELTA Pro (Wi-Fi, TCP 8055) to MQTT / Home Assistant

usage:
  ecoflow-reader --config FILE                 run the service (the add-on does this)
  ecoflow-reader --once --host ADDR            listen and print the decoded values
  ecoflow-reader --dump --host ADDR            same, plus raw frames
  ecoflow-reader --write KEY=VALUE --host ADDR [--yes] [--allow-writes]
  ecoflow-reader --list-controls

options:
  --config FILE      options.json (Home Assistant)
  --host ADDR        the unit's address for a bench run
  --port N           TCP port (default 8055)
  --write KEY=VALUE  check a control write against the unit's state; it is sent
                     only with --yes and --allow-writes, then read back
  --yes              send the write
  --allow-writes     allow writes (same as allow_writes in the options)
  --list-controls    print every control, its range and its key
  --help, --version
";

pub fn parse(argv: &[String]) -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = argv.iter();
    let value = |name: &str, it: &mut std::slice::Iter<'_, String>| -> Result<String, String> {
        it.next()
            .cloned()
            .ok_or_else(|| format!("{name} needs a value"))
    };
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--config" => a.config = Some(value("--config", &mut it)?),
            "--host" => a.host = Some(value("--host", &mut it)?),
            "--port" => {
                a.port = Some(
                    value("--port", &mut it)?
                        .parse()
                        .map_err(|_| "--port must be 1 to 65535".to_string())?,
                );
                if a.port == Some(0) {
                    return Err("--port must be 1 to 65535".into());
                }
            }
            "--write" => a.write = Some(value("--write", &mut it)?),
            "--once" => a.once = true,
            "--dump" => a.dump = true,
            "--yes" => a.yes = true,
            "--allow-writes" => a.allow_writes = true,
            "--list-controls" => a.list_controls = true,
            "--help" | "-h" => a.help = true,
            "--version" | "-V" => a.version = true,
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    if a.write.is_some() && (a.once || a.dump) {
        return Err("--write cannot be combined with --once or --dump".into());
    }
    if a.yes && a.write.is_none() {
        return Err("--yes only goes with --write".into());
    }
    Ok(a)
}

/// Split `ac_out=OFF` into the key and the value text.
pub fn parse_assignment(s: &str) -> Result<(String, String), String> {
    let (k, v) = s.split_once('=').ok_or("--write needs KEY=VALUE")?;
    if k.trim().is_empty() || v.trim().is_empty() {
        return Err("--write needs a key and a value".into());
    }
    Ok((k.trim().to_string(), v.trim().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Args, String> {
        parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn parses() {
        let a = p("--once --host unit.example --port 9000").unwrap();
        assert!(a.once);
        assert_eq!(a.host.as_deref(), Some("unit.example"));
        assert_eq!(a.port, Some(9000));
        let a = p("--write ac_out=OFF --yes --allow-writes --host h").unwrap();
        assert!(a.yes && a.allow_writes);
        assert_eq!(p("").unwrap(), Args::default());
        assert!(p("--list-controls").unwrap().list_controls);
    }

    #[test]
    fn rejects() {
        for bad in [
            "--bogus",
            "--config",
            "--port 0",
            "--port x",
            "--yes",
            "--write a=1 --once",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn assignments() {
        assert_eq!(
            parse_assignment("ac_out=OFF").unwrap(),
            ("ac_out".into(), "OFF".into())
        );
        assert_eq!(
            parse_assignment(" screen_timeout = 5 min ").unwrap().1,
            "5 min"
        );
        assert!(parse_assignment("ac_out").is_err());
        assert!(parse_assignment("=1").is_err());
        assert!(parse_assignment("a=").is_err());
    }
}
