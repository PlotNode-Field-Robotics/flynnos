//! Command line parsing (no dependencies).

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub config: Option<String>,
    /// Read once, print decoded values, exit.
    pub once: bool,
    /// Like `once`, plus every raw register.
    pub dump: bool,
    /// Bench use without a config file: one device on this port.
    pub port: Option<String>,
    pub slave: Option<u8>,
    /// Which configured device to use (needed with `--write` when there are several).
    pub device: Option<String>,
    /// Print the serial number instead of hiding it.
    pub show_serial: bool,
    /// `REG=VALUE`.
    pub write: Option<String>,
    /// Actually send the write. Without it `--write` only checks and previews.
    pub yes: bool,
    pub allow_writes: bool,
    pub allow_power_control: bool,
    pub help: bool,
    pub version: bool,
}

pub const USAGE: &str = "\
eg4-reader: EG4 3000EHV-48 to MQTT / Home Assistant

usage:
  eg4-reader --config FILE                 run the service (the add-on does this)
  eg4-reader --once [--config FILE | --port PATH]   read once and print
  eg4-reader --dump [--config FILE | --port PATH]   same, plus raw registers
  eg4-reader --write REG=VALUE [--device NAME] [--yes] ...   change a setting

options:
  --config FILE         options.json (Home Assistant) or TOML
  --port PATH           serial port for a bench test, for example /dev/ttyUSB0
  --slave N             Modbus slave id with --port (default 1)
  --device NAME         pick one configured device
  --show-serial         print the serial number (hidden by default)
  --write REG=VALUE     validate a setting write; sends only with --yes and only
                        when writes are allowed. Numbers are in volts, amps and
                        so on (324=56.4); enums take the label or the number.
  --yes                 confirm and send the write
  --allow-writes        allow writes (same as allow_writes in the config)
  --allow-power-control also allow register 420, which can switch the inverter off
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
            "--port" => a.port = Some(value("--port", &mut it)?),
            "--device" => a.device = Some(value("--device", &mut it)?),
            "--write" => a.write = Some(value("--write", &mut it)?),
            "--slave" => {
                let v = value("--slave", &mut it)?;
                a.slave = Some(
                    v.parse()
                        .map_err(|_| "--slave must be 1 to 247".to_string())?,
                );
                if !(1..=247).contains(&a.slave.unwrap_or(0)) {
                    return Err("--slave must be 1 to 247".into());
                }
            }
            "--once" => a.once = true,
            "--dump" => a.dump = true,
            "--show-serial" => a.show_serial = true,
            "--yes" => a.yes = true,
            "--allow-writes" => a.allow_writes = true,
            "--allow-power-control" => a.allow_power_control = true,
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

/// Split `335=600` into the register and the value text.
pub fn parse_assignment(s: &str) -> Result<(u16, String), String> {
    let (r, v) = s.split_once('=').ok_or("--write needs REG=VALUE")?;
    let reg: u16 = r
        .trim()
        .parse()
        .map_err(|_| format!("`{r}` is not a register number"))?;
    if v.trim().is_empty() {
        return Err("--write needs a value after the =".into());
    }
    Ok((reg, v.trim().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Args, String> {
        parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn parses() {
        let a = p("--once --port /dev/ttyUSB0 --slave 2 --show-serial").unwrap();
        assert!(a.once && a.show_serial);
        assert_eq!(a.port.as_deref(), Some("/dev/ttyUSB0"));
        assert_eq!(a.slave, Some(2));
        let a = p("--write 335=600 --yes --allow-writes --config c.json --device inv").unwrap();
        assert_eq!(a.write.as_deref(), Some("335=600"));
        assert!(a.yes && a.allow_writes && !a.allow_power_control);
        assert_eq!(a.device.as_deref(), Some("inv"));
        assert_eq!(p("").unwrap(), Args::default());
    }

    #[test]
    fn rejects() {
        for bad in [
            "--bogus",
            "--config",
            "--slave 0",
            "--slave x",
            "--yes",
            "--write 1=1 --once",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn assignments() {
        assert_eq!(parse_assignment("335=600").unwrap(), (335, "600".into()));
        assert_eq!(
            parse_assignment(" 301 = PV-Battery-Utility ").unwrap(),
            (301, "PV-Battery-Utility".into())
        );
        assert!(parse_assignment("335").is_err());
        assert!(parse_assignment("x=1").is_err());
        assert!(parse_assignment("335=").is_err());
    }
}
