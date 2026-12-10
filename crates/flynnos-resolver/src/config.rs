//! The resolver's config file (`/etc/flynnos/resolver.toml`).

use crate::dns::Zone;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub listen: SocketAddr,
    pub zone: Zone,
    pub rate_per_s: u32,
    pub burst: u32,
    pub tcp: bool,
}

fn err<T>(key: &str, want: &str) -> Result<T, String> {
    Err(format!("resolver.{key}: {want}"))
}

fn whole(t: &mut toml::Table, key: &str, default: u32, lo: u32, hi: u32) -> Result<u32, String> {
    match t.remove(key) {
        None => Ok(default),
        Some(toml::Value::Integer(n)) if (i64::from(lo)..=i64::from(hi)).contains(&n) => {
            Ok(n as u32)
        }
        Some(_) => err(key, &format!("a whole number from {lo} to {hi}")),
    }
}

fn text(t: &mut toml::Table, key: &str) -> Result<Option<String>, String> {
    match t.remove(key) {
        None => Ok(None),
        Some(toml::Value::String(s)) => Ok(Some(s)),
        Some(_) => err(key, "a string"),
    }
}

impl Config {
    pub fn parse(text_in: &str) -> Result<Config, String> {
        let mut root: toml::Table = text_in
            .parse()
            .map_err(|e| format!("not valid TOML: {e}"))?;
        let mut t = match root.remove("resolver") {
            Some(toml::Value::Table(t)) => t,
            Some(_) => return Err("resolver: must be a [resolver] table".into()),
            None => return Err("missing the [resolver] section".into()),
        };
        if let Some(k) = root.keys().next() {
            return Err(format!("unknown section `{k}` (only [resolver])"));
        }
        let listen: SocketAddr = text(&mut t, "listen")?
            .ok_or("resolver.listen: set, like 192.0.2.10:53")?
            .parse()
            .map_err(|_| "resolver.listen: an address and port like 192.0.2.10:53".to_string())?;
        if listen.ip().is_unspecified() {
            return err(
                "listen",
                "a specific address, not 0.0.0.0 or :: (answer only on the LAN address)",
            );
        }
        let names = match t.remove("names") {
            Some(toml::Value::Array(a)) => a
                .into_iter()
                .map(|v| match v {
                    toml::Value::String(s) => Ok(s),
                    _ => err("names", "a list of strings"),
                })
                .collect::<Result<Vec<String>, String>>()?,
            _ => return err("names", "a list like [\"portal.example.test\"]"),
        };
        if names.is_empty() || names.len() > 8 {
            return err("names", "1 to 8 host names");
        }
        let address: Ipv4Addr = text(&mut t, "address")?
            .ok_or("resolver.address: set, like 192.0.2.10")?
            .parse()
            .map_err(|_| "resolver.address: an IPv4 address like 192.0.2.10".to_string())?;
        let address6: Option<Ipv6Addr> = match text(&mut t, "address6")? {
            None => None,
            Some(s) => Some(
                s.parse()
                    .map_err(|_| "resolver.address6: an IPv6 address".to_string())?,
            ),
        };
        let ttl = whole(&mut t, "ttl_s", 60, 1, 3600)?;
        let rate_per_s = whole(&mut t, "rate_per_s", 20, 1, 1000)?;
        let burst = whole(&mut t, "burst", 40, 1, 1000)?;
        let tcp = match t.remove("tcp") {
            None => true,
            Some(toml::Value::Boolean(b)) => b,
            Some(_) => return err("tcp", "true or false"),
        };
        if let Some(k) = t.keys().next() {
            return err(k, "unknown key");
        }
        let zone = Zone::new(&names, address, address6, ttl)
            .map_err(|e| format!("resolver.names: {e}"))?;
        Ok(Config {
            listen,
            zone,
            rate_per_s,
            burst,
            tcp,
        })
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Config::parse(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = "[resolver]\nlisten = \"192.0.2.10:53\"\nnames = [\"portal.example.test\", \"files.example.test\"]\naddress = \"192.0.2.10\"\n";

    #[test]
    fn minimal_config_takes_the_defaults() {
        let c = Config::parse(OK).unwrap();
        assert_eq!(c.listen, "192.0.2.10:53".parse().unwrap());
        assert_eq!(c.zone.len(), 2);
        assert_eq!(
            (c.zone.ttl, c.rate_per_s, c.burst, c.tcp),
            (60, 20, 40, true)
        );
        assert_eq!(c.zone.aaaa, None);
    }

    #[test]
    fn every_key_is_read() {
        let c = Config::parse(&format!(
            "{OK}address6 = \"2001:db8::10\"\nttl_s = 300\nrate_per_s = 5\nburst = 9\ntcp = false\n"
        ))
        .unwrap();
        assert_eq!(c.zone.aaaa, Some("2001:db8::10".parse().unwrap()));
        assert_eq!(
            (c.zone.ttl, c.rate_per_s, c.burst, c.tcp),
            (300, 5, 9, false)
        );
    }

    #[test]
    fn bad_configs_say_which_key() {
        let cases = [
            ("".to_string(), "missing the [resolver]"),
            ("[resolver]\n".to_string(), "listen"),
            (OK.replace("192.0.2.10:53", "0.0.0.0:53"), "listen"),
            (OK.replace("192.0.2.10:53", "[::]:53"), "listen"),
            (OK.replace("192.0.2.10:53", "192.0.2.10"), "listen"),
            (
                OK.replace("[\"portal.example.test\", \"files.example.test\"]", "[]"),
                "names",
            ),
            (OK.replace("portal.example.test", "*.example.test"), "names"),
            (
                OK.replace("address = \"192.0.2.10\"", "address = \"::1\""),
                "address",
            ),
            (format!("{OK}ttl_s = 0"), "ttl_s"),
            (format!("{OK}ttl_s = 99999"), "ttl_s"),
            (format!("{OK}rate_per_s = \"x\""), "rate_per_s"),
            (format!("{OK}tcp = 1"), "tcp"),
            (format!("{OK}forward = \"192.0.2.1\""), "forward"),
            (format!("{OK}[other]\n"), "unknown"),
            ("[resolver".to_string(), "TOML"),
        ];
        for (text, want) in cases {
            let e = Config::parse(&text).unwrap_err();
            assert!(e.contains(want), "{text:?} -> {e}");
        }
        let nine: Vec<String> = (0..9).map(|i| format!("\"h{i}.example.test\"")).collect();
        let e = Config::parse(&OK.replace(
            "[\"portal.example.test\", \"files.example.test\"]",
            &format!("[{}]", nine.join(",")),
        ))
        .unwrap_err();
        assert!(e.contains("names"));
    }
}
