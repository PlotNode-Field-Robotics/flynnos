//! The DNS message handling: a hand-written parser for one query and the
//! builder for its answer. No I/O. Every input is hostile: nothing here
//! indexes without a bounds check, loops without a bound, or allocates by a
//! length the packet claims.

use std::net::{Ipv4Addr, Ipv6Addr};

/// The largest packet taken, on UDP and on TCP. A query for one name is far
/// smaller; anything bigger is dropped unread.
pub const MAX_PACKET: usize = 512;
/// The longest name on the wire (RFC 1035).
const MAX_NAME_WIRE: usize = 255;
/// Pointers followed in one name.
const MAX_HOPS: usize = 8;

pub const TYPE_A: u16 = 1;
pub const TYPE_AAAA: u16 = 28;
pub const TYPE_ANY: u16 = 255;
pub const CLASS_IN: u16 = 1;
pub const CLASS_ANY: u16 = 255;

pub const RCODE_OK: u8 = 0;
pub const RCODE_FORMERR: u8 = 1;
pub const RCODE_NOTIMP: u8 = 4;
pub const RCODE_REFUSED: u8 = 5;

/// A name as its labels, lower-cased. Comparing label by label (not as one
/// dotted string) means a label that itself contains a dot byte can never
/// pass for two labels.
pub type Labels = Vec<Vec<u8>>;

/// The names this resolver is the authority for, and what they point to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zone {
    names: Vec<Labels>,
    pub a: Ipv4Addr,
    pub aaaa: Option<Ipv6Addr>,
    pub ttl: u32,
}

impl Zone {
    /// `names` are dotted host names like `portal.example.test`.
    pub fn new(
        names: &[String],
        a: Ipv4Addr,
        aaaa: Option<Ipv6Addr>,
        ttl: u32,
    ) -> Result<Zone, String> {
        if names.is_empty() {
            return Err("at least one name".into());
        }
        let mut out: Vec<Labels> = Vec::new();
        for n in names {
            let l = parse_host_name(n)?;
            if !out.contains(&l) {
                out.push(l);
            }
        }
        Ok(Zone {
            names: out,
            a,
            aaaa,
            ttl,
        })
    }

    pub fn has(&self, name: &Labels) -> bool {
        self.names.contains(name)
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
}

/// A configured name: letters, digits, dashes, at least two labels, each at
/// most 63 bytes, at most 253 in all. No wildcard, no trailing dot.
pub fn parse_host_name(s: &str) -> Result<Labels, String> {
    let want =
        "a host name like portal.example.test (letters, digits, dashes, at least two labels)";
    if s.is_empty() || s.len() > 253 {
        return Err(want.into());
    }
    let labels: Labels = s
        .split('.')
        .map(|l| l.as_bytes().to_ascii_lowercase())
        .collect();
    if labels.len() < 2 {
        return Err(want.into());
    }
    for l in &labels {
        let ok = !l.is_empty()
            && l.len() <= 63
            && !l.starts_with(b"-")
            && !l.ends_with(b"-")
            && l.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'-');
        if !ok {
            return Err(want.into());
        }
    }
    Ok(labels)
}

/// Reads the name at `start`. Returns its labels and the offset just after
/// it in the stream (after the first pointer, if any). Compression pointers
/// must point strictly before the start of the run of labels they end, so
/// every jump goes backward and no loop can form; there is also a hop cap, a
/// 63-byte label cap and a 255-byte name cap. Never panics.
pub fn read_name(p: &[u8], start: usize) -> Option<(Labels, usize)> {
    let mut labels: Labels = Vec::new();
    let mut pos = start;
    let mut run_start = start;
    let mut after: Option<usize> = None;
    let mut hops = 0usize;
    let mut wire_len = 1usize; // the root byte
    loop {
        let b = *p.get(pos)?;
        match b & 0xC0 {
            0x00 => {
                let n = b as usize;
                if n == 0 {
                    return Some((labels, after.unwrap_or(pos + 1)));
                }
                let end = pos.checked_add(1)?.checked_add(n)?;
                let label = p.get(pos + 1..end)?;
                wire_len += n + 1;
                if wire_len > MAX_NAME_WIRE {
                    return None;
                }
                labels.push(label.to_ascii_lowercase());
                pos = end;
            }
            0xC0 => {
                let lo = *p.get(pos + 1)? as usize;
                let target = ((b as usize & 0x3F) << 8) | lo;
                if after.is_none() {
                    after = Some(pos + 2);
                }
                hops += 1;
                // backward only, from the run that holds this pointer, and never
                // into the 12-byte header
                if hops > MAX_HOPS || target < 12 || target >= run_start {
                    return None;
                }
                run_start = target;
                pos = target;
            }
            _ => return None, // 0x40 and 0x80 label types are not in use
        }
    }
}

/// What came of one packet.
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    /// Send these bytes back.
    Send(Vec<u8>),
    /// Say nothing (responses, runts, oversized packets).
    Drop,
}

fn header(id: u16, flags: u16, qd: u16, an: u16) -> Vec<u8> {
    let mut v = Vec::with_capacity(MAX_PACKET);
    v.extend_from_slice(&id.to_be_bytes());
    v.extend_from_slice(&flags.to_be_bytes());
    v.extend_from_slice(&qd.to_be_bytes());
    v.extend_from_slice(&an.to_be_bytes());
    v.extend_from_slice(&[0, 0, 0, 0]);
    v
}

/// Answers one packet from `zone`, or says to drop it.
///
/// - a packet that is itself a response, shorter than a header or longer
///   than [`MAX_PACKET`]: dropped (never answer an answer);
/// - not a plain query (opcode other than 0): NOTIMP;
/// - not exactly one well-formed question: FORMERR;
/// - a configured name, class IN or ANY: AA, with the A record (and AAAA when
///   set); a type we hold nothing for gets NOERROR with no answer;
/// - everything else, including every name outside the zone: REFUSED.
///
/// Answers are always well under 512 bytes, so there is no truncation.
pub fn answer(zone: &Zone, p: &[u8]) -> Reply {
    if p.len() < 12 || p.len() > MAX_PACKET {
        return Reply::Drop;
    }
    let id = u16::from_be_bytes([p[0], p[1]]);
    let flags = u16::from_be_bytes([p[2], p[3]]);
    if flags & 0x8000 != 0 {
        return Reply::Drop;
    }
    let opcode = (flags >> 11) & 0xF;
    let rd = flags & 0x0100;
    let qdcount = u16::from_be_bytes([p[4], p[5]]);
    let plain = |rcode: u8| {
        Reply::Send(header(
            id,
            0x8000 | (opcode << 11) | rd | rcode as u16,
            0,
            0,
        ))
    };
    if opcode != 0 {
        return plain(RCODE_NOTIMP);
    }
    if qdcount != 1 {
        return plain(RCODE_FORMERR);
    }
    let Some((name, after)) = read_name(p, 12) else {
        return plain(RCODE_FORMERR);
    };
    let Some(tail) = p.get(after..after + 4) else {
        return plain(RCODE_FORMERR);
    };
    let qtype = u16::from_be_bytes([tail[0], tail[1]]);
    let qclass = u16::from_be_bytes([tail[2], tail[3]]);
    let question = &p[12..after + 4];

    let ours = zone.has(&name) && (qclass == CLASS_IN || qclass == CLASS_ANY);
    if !ours {
        let mut v = header(id, 0x8000 | rd | RCODE_REFUSED as u16, 1, 0);
        v.extend_from_slice(question);
        return Reply::Send(v);
    }
    let mut rdata: Vec<(u16, Vec<u8>)> = Vec::new();
    if qtype == TYPE_A || qtype == TYPE_ANY {
        rdata.push((TYPE_A, zone.a.octets().to_vec()));
    }
    if qtype == TYPE_AAAA
        && let Some(v6) = zone.aaaa
    {
        rdata.push((TYPE_AAAA, v6.octets().to_vec()));
    }
    // 0x0400 is AA: this server is the authority for these names.
    let mut v = header(
        id,
        0x8000 | 0x0400 | rd | RCODE_OK as u16,
        1,
        rdata.len() as u16,
    );
    v.extend_from_slice(question);
    for (t, data) in rdata {
        v.extend_from_slice(&[0xC0, 0x0C]); // the question's name
        v.extend_from_slice(&t.to_be_bytes());
        v.extend_from_slice(&CLASS_IN.to_be_bytes());
        v.extend_from_slice(&zone.ttl.to_be_bytes());
        v.extend_from_slice(&(data.len() as u16).to_be_bytes());
        v.extend_from_slice(&data);
    }
    Reply::Send(v)
}

/// Builds a plain recursive-desired query for one name (used by the tests and
/// the self check).
pub fn build_query(id: u16, name: &str, qtype: u16) -> Vec<u8> {
    let mut v = header(id, 0x0100, 1, 0);
    for l in name.split('.').filter(|l| !l.is_empty()) {
        v.push(l.len() as u8);
        v.extend_from_slice(l.as_bytes());
    }
    v.push(0);
    v.extend_from_slice(&qtype.to_be_bytes());
    v.extend_from_slice(&CLASS_IN.to_be_bytes());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone() -> Zone {
        Zone::new(
            &["portal.example.test".into(), "Files.Example.Test".into()],
            Ipv4Addr::new(192, 0, 2, 10),
            Some("2001:db8::10".parse().unwrap()),
            60,
        )
        .unwrap()
    }

    fn send(r: Reply) -> Vec<u8> {
        match r {
            Reply::Send(v) => v,
            Reply::Drop => panic!("expected an answer"),
        }
    }

    fn rcode(v: &[u8]) -> u8 {
        v[3] & 0xF
    }

    fn ancount(v: &[u8]) -> u16 {
        u16::from_be_bytes([v[6], v[7]])
    }

    #[test]
    fn answers_a_for_a_configured_name_with_aa_and_the_ttl() {
        let q = build_query(0xBEEF, "portal.example.test", TYPE_A);
        let r = send(answer(&zone(), &q));
        assert_eq!(&r[0..2], &[0xBE, 0xEF]);
        assert_eq!(r[2] & 0x80, 0x80, "QR");
        assert_eq!(r[2] & 0x04, 0x04, "AA");
        assert_eq!(r[2] & 0x01, 0x01, "RD copied");
        assert_eq!(rcode(&r), 0);
        assert_eq!(ancount(&r), 1);
        // the question is echoed, then name pointer, type, class, ttl, rdlen, rdata
        let tail = &r[r.len() - 16..];
        assert_eq!(&tail[0..2], &[0xC0, 0x0C]);
        assert_eq!(&tail[2..4], &TYPE_A.to_be_bytes());
        assert_eq!(&tail[6..10], &60u32.to_be_bytes());
        assert_eq!(&tail[10..12], &[0, 4]);
        assert_eq!(&tail[12..16], &[192, 0, 2, 10]);
    }

    #[test]
    fn names_match_without_regard_to_case_and_hold_per_label() {
        let z = zone();
        for n in ["PORTAL.EXAMPLE.TEST", "files.example.test"] {
            let r = send(answer(&z, &build_query(1, n, TYPE_A)));
            assert_eq!(rcode(&r), 0);
            assert_eq!(ancount(&r), 1);
        }
        // one label holding dots is not three labels
        let mut q = header(1, 0x0100, 1, 0);
        q.push(19);
        q.extend_from_slice(b"portal.example.test");
        q.push(0);
        q.extend_from_slice(&[0, 1, 0, 1]);
        assert_eq!(rcode(&send(answer(&z, &q))), RCODE_REFUSED);
    }

    #[test]
    fn aaaa_is_answered_only_when_configured() {
        let r = send(answer(
            &zone(),
            &build_query(2, "portal.example.test", TYPE_AAAA),
        ));
        assert_eq!(ancount(&r), 1);
        assert_eq!(
            &r[r.len() - 16..],
            &"2001:db8::10".parse::<Ipv6Addr>().unwrap().octets()
        );
        let z4 = Zone::new(
            &["portal.example.test".into()],
            Ipv4Addr::new(192, 0, 2, 10),
            None,
            60,
        )
        .unwrap();
        let r = send(answer(
            &z4,
            &build_query(3, "portal.example.test", TYPE_AAAA),
        ));
        assert_eq!((rcode(&r), ancount(&r)), (0, 0), "NODATA, not an error");
    }

    #[test]
    fn other_types_for_our_names_are_empty_but_not_errors() {
        for t in [16u16, 15, 2, 6, 65, 33] {
            let r = send(answer(&zone(), &build_query(4, "portal.example.test", t)));
            assert_eq!((rcode(&r), ancount(&r)), (0, 0), "type {t}");
        }
    }

    #[test]
    fn every_other_name_is_refused_and_never_resolved() {
        for n in [
            "example.com",
            "other.example.test",
            "sub.portal.example.test",
            "example.test",
            "test",
            "",
        ] {
            let r = send(answer(&zone(), &build_query(5, n, TYPE_A)));
            assert_eq!(rcode(&r), RCODE_REFUSED, "{n:?}");
            assert_eq!(ancount(&r), 0);
            assert_eq!(r[2] & 0x04, 0, "no AA on a refusal");
        }
    }

    #[test]
    fn a_class_other_than_in_is_refused() {
        let mut q = build_query(6, "portal.example.test", TYPE_A);
        let n = q.len();
        q[n - 2..].copy_from_slice(&3u16.to_be_bytes()); // CH
        assert_eq!(rcode(&send(answer(&zone(), &q))), RCODE_REFUSED);
    }

    #[test]
    fn responses_runts_and_oversized_packets_are_dropped() {
        let z = zone();
        let mut q = build_query(7, "portal.example.test", TYPE_A);
        q[2] |= 0x80;
        assert_eq!(answer(&z, &q), Reply::Drop);
        assert_eq!(answer(&z, &[]), Reply::Drop);
        assert_eq!(answer(&z, &[0; 11]), Reply::Drop);
        let mut big = build_query(7, "portal.example.test", TYPE_A);
        big.resize(MAX_PACKET + 1, 0);
        assert_eq!(answer(&z, &big), Reply::Drop);
        big.truncate(MAX_PACKET);
        assert!(matches!(answer(&z, &big), Reply::Send(_)), "512 is taken");
    }

    #[test]
    fn a_non_query_opcode_is_notimp_and_a_bad_question_count_is_formerr() {
        let mut q = build_query(8, "portal.example.test", TYPE_A);
        q[2] |= 4 << 3; // opcode 4 (NOTIFY)
        assert_eq!(rcode(&send(answer(&zone(), &q))), RCODE_NOTIMP);
        let mut q = build_query(8, "portal.example.test", TYPE_A);
        q[5] = 2;
        assert_eq!(rcode(&send(answer(&zone(), &q))), RCODE_FORMERR);
        q[5] = 0;
        assert_eq!(rcode(&send(answer(&zone(), &q))), RCODE_FORMERR);
    }

    #[test]
    fn every_truncation_of_a_query_is_handled() {
        let q = build_query(9, "portal.example.test", TYPE_A);
        for n in 0..=q.len() {
            let r = answer(&zone(), &q[..n]);
            if n < 12 {
                assert_eq!(r, Reply::Drop);
            } else if n < q.len() {
                assert_eq!(rcode(&send(r)), RCODE_FORMERR, "cut at {n}");
            } else {
                assert_eq!(ancount(&send(r)), 1);
            }
        }
    }

    #[test]
    fn compression_loops_and_forward_pointers_end() {
        let z = zone();
        // pointer to itself
        let mut q = header(1, 0, 1, 0);
        q.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1]);
        assert_eq!(rcode(&send(answer(&z, &q))), RCODE_FORMERR);
        // a label then a pointer back to the label: a loop
        let mut q = header(1, 0, 1, 0);
        q.extend_from_slice(&[1, b'a', 0xC0, 0x0C, 0, 1, 0, 1]);
        assert_eq!(rcode(&send(answer(&z, &q))), RCODE_FORMERR);
        // pointer forward, pointer into the header, pointer past the end
        for target in [0x0020u16, 0x0004, 0x3FFF] {
            let mut q = header(1, 0, 1, 0);
            q.extend_from_slice(&(0xC000 | target).to_be_bytes());
            q.extend_from_slice(&[0, 1, 0, 1]);
            assert_eq!(rcode(&send(answer(&z, &q))), RCODE_FORMERR);
        }
        // a pointer that is cut in half
        let mut q = header(1, 0, 1, 0);
        q.push(0xC0);
        assert_eq!(rcode(&send(answer(&z, &q))), RCODE_FORMERR);
        // a chain of backward pointers longer than the hop cap
        let mut p = vec![0u8; 12];
        p.extend_from_slice(&[0]); // offset 12: the root name
        for i in 0..20u16 {
            let at = p.len();
            let target = if i == 0 { 12 } else { at - 2 };
            p.extend_from_slice(&(0xC000 | target as u16).to_be_bytes());
        }
        assert_eq!(read_name(&p, p.len() - 2), None);
        // a short backward chain is fine
        let mut p = vec![0u8; 12];
        p.extend_from_slice(&[1, b'a', 0]); // 12: "a"
        p.extend_from_slice(&[0xC0, 12]); // 15: pointer to it
        assert_eq!(read_name(&p, 15), Some((vec![b"a".to_vec()], 17)));
    }

    #[test]
    fn oversized_labels_and_names_are_refused_not_followed() {
        let z = zone();
        // a 64-byte label (the length byte 0x40 is not a label type)
        let mut q = header(1, 0, 1, 0);
        q.push(64);
        q.extend_from_slice(&[b'a'; 64]);
        q.extend_from_slice(&[0, 0, 1, 0, 1]);
        assert_eq!(rcode(&send(answer(&z, &q))), RCODE_FORMERR);
        // 130 two-byte labels is a 391-byte name
        let mut q = header(1, 0, 1, 0);
        for _ in 0..130 {
            q.extend_from_slice(&[1, b'a']);
        }
        q.extend_from_slice(&[0, 0, 1, 0, 1]);
        assert_eq!(rcode(&send(answer(&z, &q))), RCODE_FORMERR);
        // a label that claims more bytes than the packet holds
        let mut q = header(1, 0, 1, 0);
        q.extend_from_slice(&[63, b'a', b'b']);
        assert_eq!(rcode(&send(answer(&z, &q))), RCODE_FORMERR);
        // the longest legal name wire length (255) is read
        let mut p = vec![0u8; 12];
        for _ in 0..3 {
            p.push(63);
            p.extend_from_slice(&[b'a'; 63]);
        }
        p.push(61);
        p.extend_from_slice(&[b'a'; 61]);
        p.push(0);
        assert!(read_name(&p, 12).is_some());
        let n = p.len();
        p[n - 63] = 62; // one byte longer: 256
        p.insert(n - 1, b'a');
        assert_eq!(read_name(&p, 12), None);
    }

    /// A tiny xorshift so the junk is the same on every run.
    fn rng(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    #[test]
    fn random_junk_and_mutated_queries_never_panic() {
        let z = zone();
        let base = build_query(0x1234, "portal.example.test", TYPE_A);
        let mut s = 0x9E3779B97F4A7C15u64;
        for _ in 0..20_000 {
            let mut p = if rng(&mut s).is_multiple_of(2) {
                base.clone()
            } else {
                let n = (rng(&mut s) % 600) as usize;
                (0..n).map(|_| rng(&mut s) as u8).collect()
            };
            if !p.is_empty() {
                for _ in 0..(rng(&mut s) % 6) {
                    let i = (rng(&mut s) as usize) % p.len();
                    p[i] = rng(&mut s) as u8;
                }
                if rng(&mut s).is_multiple_of(4) {
                    let n = (rng(&mut s) as usize) % (p.len() + 1);
                    p.truncate(n);
                }
            }
            if let Reply::Send(r) = answer(&z, &p) {
                assert!(r.len() <= MAX_PACKET && r.len() >= 12);
                assert_eq!(r[2] & 0x80, 0x80, "only ever a response");
            }
            let _ = read_name(&p, (rng(&mut s) as usize) % 700);
        }
    }

    #[test]
    fn host_names_are_checked() {
        assert!(parse_host_name("portal.example.test").is_ok());
        for bad in [
            "",
            "portal",
            ".example.test",
            "a..test",
            "a.test.",
            "*.example.test",
            "-a.example.test",
            "a-.example.test",
            "a b.test",
            "päl.example.test",
        ] {
            assert!(parse_host_name(bad).is_err(), "{bad:?}");
        }
        let long = format!("{}.test", "a".repeat(64));
        assert!(parse_host_name(&long).is_err());
        let long = vec!["a".repeat(60); 5].join(".");
        assert!(parse_host_name(&long).is_err());
        assert!(Zone::new(&[], Ipv4Addr::LOCALHOST, None, 60).is_err());
    }
}
