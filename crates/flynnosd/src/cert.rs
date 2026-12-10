//! The Portal certificate's days left (Portal stage 1, M1; FT-242).
//!
//! Caddy keeps each certificate it obtains as a PEM file in its own storage,
//! `<cert_dir>/<issuer>/<host>/<host>.crt`. This module reads only those
//! public `.crt` files (never the `.key` beside them, never a DNS token, and
//! it does not call Caddy's admin API, which has no certificate expiry), finds
//! the `notAfter` date in the DER with a small hand-written walker, and says
//! how many days are left. std only; no dependency.

use std::io::Read;
use std::path::Path;

/// What the certificate check says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CertState {
    /// Days left are at or above the warning threshold.
    Ok,
    /// Fewer days left than the threshold (Caddy renews well before this, so
    /// a renewal is failing).
    Warn,
    /// The certificate has expired.
    Expired,
    /// No certificate file was found for a host.
    Missing,
    /// A file was found but could not be read as a certificate.
    Unreadable,
}

impl CertState {
    pub fn as_str(self) -> &'static str {
        match self {
            CertState::Ok => "ok",
            CertState::Warn => "warn",
            CertState::Expired => "expired",
            CertState::Missing => "missing",
            CertState::Unreadable => "unreadable",
        }
    }

    pub fn is_bad(self) -> bool {
        self != CertState::Ok
    }
}

/// The answer for the whole Portal host list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CertHealth {
    pub state: CertState,
    /// The smallest number of whole days left among the hosts that have a
    /// readable certificate (negative once expired).
    pub days_left: Option<i64>,
}

impl CertHealth {
    pub fn json(&self) -> String {
        let days = match self.days_left {
            Some(d) => d.to_string(),
            None => "null".to_string(),
        };
        format!(
            "{{\"state\":\"{}\",\"days_left\":{days}}}",
            self.state.as_str()
        )
    }
}

/// Check every host's certificate under `cert_dir` at `now_s` (Unix seconds).
/// The worst state wins; `days_left` is the smallest among readable ones.
pub fn check(cert_dir: &Path, hosts: &[String], warn_days: u32, now_s: i64) -> CertHealth {
    let mut state = CertState::Ok;
    let mut days: Option<i64> = None;
    let rank = |s: CertState| match s {
        CertState::Ok => 0,
        CertState::Warn => 1,
        CertState::Unreadable => 2,
        CertState::Missing => 3,
        CertState::Expired => 4,
    };
    if hosts.is_empty() {
        return CertHealth {
            state: CertState::Missing,
            days_left: None,
        };
    }
    for h in hosts {
        let (s, d) = check_host(cert_dir, h, warn_days, now_s);
        if let Some(d) = d {
            days = Some(days.map_or(d, |x| x.min(d)));
        }
        if rank(s) > rank(state) {
            state = s;
        }
    }
    CertHealth {
        state,
        days_left: days,
    }
}

fn check_host(cert_dir: &Path, host: &str, warn_days: u32, now_s: i64) -> (CertState, Option<i64>) {
    // The names Caddy may have stored it under: the host itself, or a wildcard
    // for its parent domain.
    let mut names = vec![host.to_string()];
    if let Some((_, parent)) = host.split_once('.') {
        names.push(format!("wildcard_.{parent}"));
    }
    let Ok(issuers) = std::fs::read_dir(cert_dir) else {
        return (CertState::Missing, None);
    };
    let mut best: Option<i64> = None;
    let mut found = false;
    for issuer in issuers.flatten() {
        for n in &names {
            let f = issuer.path().join(n).join(format!("{n}.crt"));
            let Some(text) = read_capped(&f) else {
                continue;
            };
            found = true;
            if let Some(end) = not_after_from_pem(&text) {
                best = Some(best.map_or(end, |b| b.max(end)));
            }
        }
    }
    if !found {
        return (CertState::Missing, None);
    }
    let Some(end) = best else {
        return (CertState::Unreadable, None);
    };
    let days = (end - now_s).div_euclid(86_400);
    let state = if end <= now_s {
        CertState::Expired
    } else if days < i64::from(warn_days) {
        CertState::Warn
    } else {
        CertState::Ok
    };
    (state, Some(days))
}

/// The most of a `.crt` that is read: a real chain is a few KB.
const MAX_CRT_BYTES: u64 = 64 * 1024;

/// Read a file's first `MAX_CRT_BYTES` as text (bad UTF-8 is replaced, so a
/// binary file counts as found but unreadable, not as missing). None when
/// the file does not exist or cannot be opened.
fn read_capped(f: &Path) -> Option<String> {
    let mut buf = Vec::new();
    let file = std::fs::File::open(f).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    // A read error mid-way still means the file is there.
    let _ = file.take(MAX_CRT_BYTES).read_to_end(&mut buf);
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// `notAfter` of the first certificate in a PEM text, as Unix seconds.
pub fn not_after_from_pem(pem: &str) -> Option<i64> {
    let start = pem.find("-----BEGIN CERTIFICATE-----")? + "-----BEGIN CERTIFICATE-----".len();
    let end = pem[start..].find("-----END CERTIFICATE-----")? + start;
    let der = base64(&pem[start..end])?;
    not_after_from_der(&der)
}

fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// One DER element: (tag, content, the rest after it).
fn tlv(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let tag = *b.first()?;
    let l0 = *b.get(1)?;
    let (len, hdr) = if l0 < 0x80 {
        (usize::from(l0), 2)
    } else {
        let n = usize::from(l0 & 0x7f);
        if n == 0 || n > 4 {
            return None;
        }
        let mut len = 0usize;
        for i in 0..n {
            len = (len << 8) | usize::from(*b.get(2 + i)?);
        }
        (len, 2 + n)
    };
    let end = hdr.checked_add(len)?;
    Some((tag, b.get(hdr..end)?, b.get(end..)?))
}

fn not_after_from_der(der: &[u8]) -> Option<i64> {
    // Certificate ::= SEQUENCE { tbsCertificate SEQUENCE { ... }, ... }
    let (t, cert, _) = tlv(der)?;
    if t != 0x30 {
        return None;
    }
    let (t, tbs, _) = tlv(cert)?;
    if t != 0x30 {
        return None;
    }
    let mut rest = tbs;
    // Optional [0] version, then serial, signature, issuer, validity.
    let (t, _, r) = tlv(rest)?;
    if t == 0xa0 {
        rest = r;
    }
    for _ in 0..3 {
        rest = tlv(rest)?.2; // serial, signature algorithm, issuer
    }
    let (t, validity, _) = tlv(rest)?;
    if t != 0x30 {
        return None;
    }
    let (_, _, after_start) = tlv(validity)?; // notBefore
    let (t, v, _) = tlv(after_start)?;
    parse_time(t, v)
}

/// Two ASCII digits at `i`, as a number. Never slices, so any byte is safe.
fn two(v: &[u8], i: usize) -> Option<i64> {
    let (a, b) = (*v.get(i)?, *v.get(i + 1)?);
    if a.is_ascii_digit() && b.is_ascii_digit() {
        Some(i64::from(a - b'0') * 10 + i64::from(b - b'0'))
    } else {
        None
    }
}

fn parse_time(tag: u8, v: &[u8]) -> Option<i64> {
    // UTCTime YYMMDDHHMMSSZ, GeneralizedTime YYYYMMDDHHMMSSZ: ASCII digits
    // and a final Z, nothing else (no signs, no multi-byte text).
    let (body, last) = v.split_at(v.len().checked_sub(1)?);
    if last != b"Z" {
        return None;
    }
    let (year, at) = match tag {
        0x17 if body.len() == 12 => {
            let yy = two(body, 0)?;
            (if yy < 50 { 2000 + yy } else { 1900 + yy }, 2)
        }
        0x18 if body.len() == 14 => (two(body, 0)? * 100 + two(body, 2)?, 4),
        _ => return None,
    };
    let (mo, d, h, mi, se) = (
        two(body, at)?,
        two(body, at + 2)?,
        two(body, at + 4)?,
        two(body, at + 6)?,
        two(body, at + 8)?,
    );
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let max_day = match mo {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if !(1..=max_day).contains(&d) || h > 23 || mi > 59 || se > 60 {
        return None;
    }
    Some(days_from_civil(year, mo, d) * 86_400 + h * 3600 + mi * 60 + se)
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn len(n: usize) -> Vec<u8> {
        if n < 0x80 {
            vec![n as u8]
        } else {
            vec![0x82, (n >> 8) as u8, n as u8]
        }
    }

    fn el(tag: u8, body: &[u8]) -> Vec<u8> {
        let mut v = vec![tag];
        v.extend(len(body.len()));
        v.extend(body);
        v
    }

    /// A structurally valid, synthetic certificate shell with the given
    /// notAfter (UTCTime text): the walker needs nothing else.
    fn fake_cert_der(not_after: &str, generalized: bool) -> Vec<u8> {
        let mut tbs = el(0xa0, &el(0x02, &[2]));
        tbs.extend(el(0x02, &[1, 2, 3])); // serial
        tbs.extend(el(0x30, &el(0x06, &[1, 2]))); // signature algorithm
        tbs.extend(el(0x30, &el(0x31, &[]))); // issuer
        let tag = if generalized { 0x18 } else { 0x17 };
        let mut validity = el(0x17, b"260101000000Z");
        validity.extend(el(tag, not_after.as_bytes()));
        tbs.extend(el(0x30, &validity));
        tbs.extend(el(0x30, &[])); // subject
        el(0x30, &el(0x30, &tbs))
    }

    fn b64(b: &[u8]) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for c in b.chunks(3) {
            let n = (u32::from(c[0]) << 16)
                | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
                | u32::from(*c.get(2).unwrap_or(&0));
            for i in 0..4 {
                if i <= c.len() {
                    s.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
                } else {
                    s.push('=');
                }
            }
        }
        s
    }

    fn pem(not_after: &str, generalized: bool) -> String {
        let b = b64(&fake_cert_der(not_after, generalized));
        let lines: Vec<&str> = b
            .as_bytes()
            .chunks(64)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect();
        format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            lines.join("\n")
        )
    }

    // 2027-03-01T00:00:00Z
    const MAR_1: i64 = 1_803_859_200;

    #[test]
    fn civil_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(2027, 3, 1) * 86_400, MAR_1);
    }

    #[test]
    fn reads_not_after_in_both_time_forms() {
        assert_eq!(
            not_after_from_pem(&pem("270301000000Z", false)),
            Some(MAR_1)
        );
        assert_eq!(
            not_after_from_pem(&pem("20270301000000Z", true)),
            Some(MAR_1)
        );
        assert_eq!(not_after_from_pem("not a pem"), None);
        assert_eq!(
            not_after_from_pem("-----BEGIN CERTIFICATE-----\n!!!\n-----END CERTIFICATE-----"),
            None
        );
        assert_eq!(not_after_from_der(&[0x30, 0x03, 0x01]), None);
    }

    fn store(host: &str, issuer: &str, text: &str) -> tempdir::Dir {
        let d = tempdir::Dir::new();
        let p = d.path().join(issuer).join(host);
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join(format!("{host}.crt")), text).unwrap();
        // The key sits beside it and is never read: it holds a valid
        // certificate that expires much later, so reading it would show.
        fs::write(p.join(format!("{host}.key")), pem("350301000000Z", false)).unwrap();
        d
    }

    /// A tiny self-cleaning temp dir (no dependency).
    mod tempdir {
        use std::path::{Path, PathBuf};
        pub struct Dir(PathBuf);
        impl Dir {
            pub fn new() -> Dir {
                static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                let p = std::env::temp_dir().join(format!(
                    "flynnosd-cert-{}-{}",
                    std::process::id(),
                    N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                ));
                std::fs::create_dir_all(&p).unwrap();
                Dir(p)
            }
            pub fn path(&self) -> &Path {
                &self.0
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    fn hosts(h: &[&str]) -> Vec<String> {
        h.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn days_left_and_the_warning_threshold() {
        let d = store("portal.example", "issuer-a", &pem("270301000000Z", false));
        let h = hosts(&["portal.example"]);
        let at = |days_before: i64| MAR_1 - days_before * 86_400 - 3600;
        let c = check(d.path(), &h, 14, at(40));
        assert_eq!((c.state, c.days_left), (CertState::Ok, Some(40)));
        let c = check(d.path(), &h, 14, at(14));
        assert_eq!((c.state, c.days_left), (CertState::Ok, Some(14)));
        let c = check(d.path(), &h, 14, at(13));
        assert_eq!((c.state, c.days_left), (CertState::Warn, Some(13)));
        assert_eq!(check(d.path(), &h, 14, MAR_1 - 1).state, CertState::Warn);
        let c = check(d.path(), &h, 14, MAR_1 + 86_400);
        assert_eq!((c.state, c.days_left), (CertState::Expired, Some(-1)));
        assert_eq!(c.json(), "{\"state\":\"expired\",\"days_left\":-1}");
    }

    #[test]
    fn missing_unreadable_and_wildcard() {
        let d = store("portal.example", "i", "garbage");
        assert_eq!(
            check(d.path(), &hosts(&["portal.example"]), 14, 0).state,
            CertState::Unreadable
        );
        assert_eq!(
            check(d.path(), &hosts(&["other.example"]), 14, 0),
            CertHealth {
                state: CertState::Missing,
                days_left: None
            }
        );
        assert_eq!(
            check(
                Path::new("/nonexistent-dir-192-0-2"),
                &hosts(&["a.b"]),
                14,
                0
            )
            .state,
            CertState::Missing
        );
        assert_eq!(check(d.path(), &[], 14, 0).state, CertState::Missing);
        // A wildcard stored under its Caddy name covers a host in that domain.
        let w = store("wildcard_.example", "i", &pem("270301000000Z", false));
        let c = check(
            w.path(),
            &hosts(&["portal.example"]),
            14,
            MAR_1 - 30 * 86_400,
        );
        assert_eq!((c.state, c.days_left), (CertState::Ok, Some(30)));
    }

    #[test]
    fn worst_host_wins() {
        let d = store("a.example", "i", &pem("270301000000Z", false));
        let p = d.path().join("i").join("b.example");
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("b.example.crt"), pem("270217000000Z", false)).unwrap();
        let c = check(
            d.path(),
            &hosts(&["a.example", "b.example"]),
            14,
            MAR_1 - 20 * 86_400,
        );
        // b expires 12 days before a: 8 days left, a warning.
        assert_eq!((c.state, c.days_left), (CertState::Warn, Some(8)));
        let c = check(
            d.path(),
            &hosts(&["a.example", "c.example"]),
            14,
            MAR_1 - 20 * 86_400,
        );
        assert_eq!((c.state, c.days_left), (CertState::Missing, Some(20)));
    }

    #[test]
    fn hostile_times_never_panic() {
        // The reviewer's input: a multi-byte char puts a byte index mid-char.
        for t in [0x17u8, 0x18] {
            for bad in [
                "a€12345678Z".as_bytes(),
                "a€1234567890Z".as_bytes(),
                "€€€€€€€€€€€€Z".as_bytes(),
                "+60301000000Z".as_bytes(),
                "-60301000000Z".as_bytes(),
                "+0270301000000Z".as_bytes(),
                "270301000000".as_bytes(),
                "270301 00000Z".as_bytes(),
                b"270231000000Z",
                b"270301000000\xffZ",
                b"\xff\xfe\xfd",
                b"Z",
                b"",
            ] {
                assert_eq!(parse_time(t, bad), None, "{t:x} {bad:?}");
            }
        }
        assert_eq!(parse_time(0x17, b"280229000000Z").is_some(), true);
        assert_eq!(parse_time(0x17, b"270229000000Z"), None);
        assert_eq!(parse_time(0x17, b"270431000000Z"), None);
        assert_eq!(parse_time(0x18, b"21000229000000Z"), None);
        assert_eq!(parse_time(0x18, b"20000229000000Z").is_some(), true);
    }

    #[test]
    fn hostile_certificates_do_not_panic() {
        // A valid shell with a hostile notAfter, both forms.
        assert_eq!(not_after_from_pem(&pem("a€12345678Z", false)), None);
        assert_eq!(not_after_from_pem(&pem("a€1234567890Z", true)), None);
        // Truncations of a good certificate at every length.
        let good = fake_cert_der("270301000000Z", false);
        for n in 0..good.len() {
            let _ = not_after_from_der(&good[..n]);
        }
        // Every single-byte corruption of it.
        for i in 0..good.len() {
            for v in [0x00u8, 0x7f, 0x80, 0x81, 0x84, 0xff, 0xe2] {
                let mut d = good.clone();
                d[i] = v;
                let _ = not_after_from_der(&d);
            }
        }
        // Huge and absurd lengths, deep nesting, empty and junk input.
        for d in [
            &[0x30u8, 0x84, 0xff, 0xff, 0xff, 0xff][..],
            &[0x30, 0x88, 1, 2, 3, 4, 5, 6, 7, 8],
            &[0x30, 0x80],
            &[0x30, 0x81],
            &[0x30],
            &[],
            &[0xff; 64],
        ] {
            assert_eq!(not_after_from_der(d), None);
        }
        for p in [
            "-----BEGIN CERTIFICATE-----",
            "-----END CERTIFICATE-----\n-----BEGIN CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----€€€-----END CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----\u{0}\n-----END CERTIFICATE-----",
        ] {
            assert_eq!(not_after_from_pem(p), None);
        }
    }

    #[test]
    fn binary_and_oversized_files_are_unreadable_not_missing() {
        let d = store("portal.example", "i", "x");
        let f = d.path().join("i/portal.example/portal.example.crt");
        fs::write(&f, [0xffu8, 0xfe, 0x00, 0x80]).unwrap();
        let h = hosts(&["portal.example"]);
        assert_eq!(check(d.path(), &h, 14, 0).state, CertState::Unreadable);
        // A huge file is read only up to the cap, so a good cert after the
        // cap is not seen, and nothing blows up.
        let mut big = vec![b' '; 70 * 1024];
        big.extend(pem("270301000000Z", false).bytes());
        fs::write(&f, big).unwrap();
        assert_eq!(check(d.path(), &h, 14, 0).state, CertState::Unreadable);
        // A directory named like the file is not a certificate.
        fs::remove_file(&f).unwrap();
        fs::create_dir(&f).unwrap();
        assert_eq!(check(d.path(), &h, 14, 0).state, CertState::Missing);
    }
}
