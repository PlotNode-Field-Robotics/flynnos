//! Command line (no dependencies).

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// Run the service (the default).
    Run,
    /// Log in (interactive) and store the session token.
    Login,
    /// Home Assistant add-on: act on the login options, print one word.
    LoginStep,
    /// Poll once and print a summary (no MQTT).
    Once,
    Help,
    Version,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Args {
    pub command: Command,
    pub config: Option<String>,
    pub session_file: Option<String>,
    /// With `once`: also print the topology JSON (it has MACs and names).
    pub topology: bool,
}

pub const USAGE: &str = "\
eero-reader: read-only eero mesh to MQTT / Home Assistant

usage:
  eero-reader login [--config FILE] [--session-file PATH]
      ask for your phone or email, then the code eero sends; stores the
      session token in the session file (mode 0600). Run it as the service user.
  eero-reader login-step --config FILE
      (add-on) act on the login_identity / login_code options; prints one
      word for the run script: none, waiting, code_sent, logged_in, failed
  eero-reader run --config FILE         run the service (systemd does this)
  eero-reader once --config FILE [--topology]
      poll eero once and print a summary (counts, no MACs); --topology also
      prints the full graph JSON
  eero-reader --help | --version

The token is never printed. Nothing here changes anything on your network.
";

pub fn parse(argv: &[String]) -> Result<Args, String> {
    let mut a = Args {
        command: Command::Run,
        config: None,
        session_file: None,
        topology: false,
    };
    let mut it = argv.iter();
    let mut first = true;
    while let Some(arg) = it.next() {
        let value = |name: &str, it: &mut std::slice::Iter<'_, String>| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match arg.as_str() {
            "login" if first => a.command = Command::Login,
            "run" if first => a.command = Command::Run,
            "once" if first => a.command = Command::Once,
            "login-step" if first => a.command = Command::LoginStep,
            "--config" => a.config = Some(value("--config", &mut it)?),
            "--session-file" => a.session_file = Some(value("--session-file", &mut it)?),
            "--topology" => a.topology = true,
            "--help" | "-h" | "help" => a.command = Command::Help,
            "--version" | "-V" => a.command = Command::Version,
            other => return Err(format!("unknown argument `{other}`")),
        }
        first = false;
    }
    if a.topology && a.command != Command::Once {
        return Err("--topology only goes with `once`".into());
    }
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Args, String> {
        parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn parses() {
        assert_eq!(p("login").unwrap().command, Command::Login);
        let a = p("login --session-file /x/s --config /c.toml").unwrap();
        assert_eq!(
            (a.session_file.as_deref(), a.config.as_deref()),
            (Some("/x/s"), Some("/c.toml"))
        );
        assert_eq!(p("run --config c").unwrap().command, Command::Run);
        assert_eq!(p("--config c").unwrap().command, Command::Run);
        assert!(p("once --config c --topology").unwrap().topology);
        assert_eq!(p("--help").unwrap().command, Command::Help);
    }

    #[test]
    fn rejects() {
        for bad in [
            "--bogus",
            "--config",
            "login extra",
            "run --topology",
            "--session-file",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }
}
