//! Signed checkpoints in the C2SP formats (FT-201), std only.
//!
//! Three small pieces, each following its spec:
//!
//! - **RFC 6962 Merkle tree hashing** (section 2.1): a leaf hashes as
//!   `SHA-256(0x00 || data)`, an inner node as `SHA-256(0x01 || left ||
//!   right)`, the empty tree as `SHA-256("")`, and a tree of `n > 1` leaves
//!   splits at the largest power of two below `n`. [`Tree`] keeps only the
//!   right edge (one hash per set bit of the size), so it grows one leaf at a
//!   time and gives the root at any size it passes.
//! - **Signed notes** (c2sp.org/signed-note): the note text (UTF-8, ending in
//!   a newline, no control characters but newline), an empty line, then one
//!   or more signature lines `— <key name> <base64(key ID || signature)>`.
//!   The key ID is the first four bytes, big-endian, of `SHA-256(key name ||
//!   0x0A || type || public key)`; type `0x01` is Ed25519 over the note
//!   text. A verifier key (vkey) is `<name>+<hex key ID>+<base64(type ||
//!   public key)>`. Unknown keys are ignored, a known key that fails rejects
//!   the note, and a note with no good signature by a known key is rejected.
//! - **Checkpoints** (c2sp.org/tlog-checkpoint): the note text is the origin
//!   line, the tree size in decimal (no leading zeros), the base64 root hash
//!   at that size, then optional non-empty extension lines. A log signs its
//!   own checkpoints with an Ed25519 signed-note key named after the origin.
//!
//! Base64 is RFC 4648 with padding; decoding here rejects any text that does
//! not re-encode to itself (both specs require canonical encodings).

use disc_sha256::{Sha256, sha256};
use flynnos_sextant::b64;
use std::fmt::Write as _;

/// The signed-note signature type for Ed25519 (c2sp.org/signed-note).
pub const ED25519: u8 = 0x01;
/// The longest key name or origin accepted.
pub const MAX_NAME: usize = 200;
/// The largest note read (a checkpoint is a few hundred bytes).
pub const MAX_NOTE: usize = 64 * 1024;
/// The most signature lines read (the spec asks verifiers to take at least 16).
pub const MAX_SIGS: usize = 64;

// ---------------------------------------------------------------- RFC 6962

/// The hash of one leaf: `SHA-256(0x00 || data)`.
pub fn leaf_hash(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(&[0x00]);
    h.update(data);
    h.finalize()
}

/// The hash of an inner node: `SHA-256(0x01 || left || right)`.
pub fn node_hash(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(&[0x01]);
    h.update(left);
    h.update(right);
    h.finalize()
}

/// A Merkle tree that grows one leaf at a time. It holds the roots of the
/// perfect subtrees along the right edge, largest first: one per set bit of
/// the size, so at most 64.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tree {
    edge: Vec<[u8; 32]>,
    size: u64,
}

impl Tree {
    pub fn new() -> Tree {
        Tree::default()
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    /// Add one leaf (its data, hashed here as a leaf).
    pub fn push(&mut self, data: &[u8]) {
        let mut h = leaf_hash(data);
        let mut n = self.size;
        while n & 1 == 1 {
            let left = self.edge.pop().expect("one edge hash per set bit");
            h = node_hash(&left, &h);
            n >>= 1;
        }
        self.edge.push(h);
        self.size += 1;
    }

    /// The RFC 6962 root at the current size.
    pub fn root(&self) -> [u8; 32] {
        let Some((last, rest)) = self.edge.split_last() else {
            return sha256(b"");
        };
        rest.iter()
            .rev()
            .fold(*last, |acc, left| node_hash(left, &acc))
    }
}

// ---------------------------------------------------------------- base64

/// Strict, canonical base64: decodes only text that encodes back to itself.
pub fn b64_decode(text: &str) -> Option<Vec<u8>> {
    let raw = b64::decode(text)?;
    (b64::encode(&raw) == text).then_some(raw)
}

pub fn b64_encode(data: &[u8]) -> String {
    b64::encode(data)
}

pub fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        let _ = write!(s, "{x:02x}");
    }
    s
}

/// Lowercase hex of exactly `N` bytes.
pub fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != N * 2
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let mut out = [0u8; N];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

// ---------------------------------------------------------------- signed notes

/// A signed-note key name: not empty, no Unicode space, no `+`, no control
/// character, at most [`MAX_NAME`] bytes.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && !name
            .chars()
            .any(|c| c.is_whitespace() || c == '+' || c.is_control())
}

/// `SHA-256(name || 0x0A || type || public key)[:4]`, big-endian.
pub fn key_id(name: &str, kind: u8, public_key: &[u8]) -> u32 {
    let mut h = Sha256::new();
    h.update(name.as_bytes());
    h.update(b"\n");
    h.update(&[kind]);
    h.update(public_key);
    let d = h.finalize();
    u32::from_be_bytes([d[0], d[1], d[2], d[3]])
}

/// A verifier key: `<name>+<hex key ID>+<base64(type || public key)>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vkey {
    pub name: String,
    pub id: u32,
    pub kind: u8,
    pub key: Vec<u8>,
}

impl Vkey {
    /// The vkey of an Ed25519 public key named `name`.
    pub fn ed25519(name: &str, public_key: &[u8; 32]) -> Vkey {
        Vkey {
            name: name.to_string(),
            id: key_id(name, ED25519, public_key),
            kind: ED25519,
            key: public_key.to_vec(),
        }
    }

    pub fn parse(text: &str) -> Result<Vkey, String> {
        let mut parts = text.splitn(3, '+');
        let (Some(name), Some(id), Some(key)) = (parts.next(), parts.next(), parts.next()) else {
            return Err("a vkey is name+id+key".into());
        };
        if !valid_name(name) {
            return Err("the vkey's name is not a valid key name".into());
        }
        let id = unhex::<4>(id)
            .map(u32::from_be_bytes)
            .ok_or("the vkey's id is not 8 lowercase hex digits")?;
        let raw = b64_decode(key).ok_or("the vkey's key is not canonical base64")?;
        let (&kind, key) = raw.split_first().ok_or("the vkey's key is empty")?;
        if kind == ED25519 && key.len() != 32 {
            return Err("an Ed25519 vkey holds a 32-byte key".into());
        }
        if kind == ED25519 && key_id(name, kind, key) != id {
            return Err("the vkey's id does not match its name and key".into());
        }
        Ok(Vkey {
            name: name.to_string(),
            id,
            kind,
            key: key.to_vec(),
        })
    }

    pub fn render(&self) -> String {
        let mut raw = vec![self.kind];
        raw.extend_from_slice(&self.key);
        format!(
            "{}+{}+{}",
            self.name,
            hex(&self.id.to_be_bytes()),
            b64_encode(&raw)
        )
    }
}

/// One signature line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SigLine {
    pub name: String,
    pub id: u32,
    pub sig: Vec<u8>,
}

const DASH: &str = "\u{2014} ";

/// A signed note: its text (ending in a newline) and its signatures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub text: String,
    pub sigs: Vec<SigLine>,
}

impl Note {
    pub fn parse(note: &str) -> Result<Note, String> {
        if note.len() > MAX_NOTE {
            return Err("the note is too large".into());
        }
        if note.chars().any(|c| c.is_control() && c != '\n') {
            return Err("the note holds a control character".into());
        }
        if !note.ends_with('\n') {
            return Err("the note does not end in a newline".into());
        }
        // the separator is the last empty line
        let at = note
            .rfind("\n\n")
            .ok_or("the note has no empty line before its signatures")?;
        let text = &note[..=at];
        let mut sigs = Vec::new();
        for line in note[at + 2..].split_terminator('\n') {
            if sigs.len() == MAX_SIGS {
                return Err("the note has too many signatures".into());
            }
            let rest = line
                .strip_prefix(DASH)
                .ok_or("a signature line does not start with an em dash and a space")?;
            let (name, b) = rest
                .split_once(' ')
                .ok_or("a signature line has no signature")?;
            if !valid_name(name) {
                return Err("a signature line's key name is not valid".into());
            }
            let raw = b64_decode(b).ok_or("a signature is not canonical base64")?;
            if raw.len() < 5 {
                return Err("a signature is too short".into());
            }
            sigs.push(SigLine {
                name: name.to_string(),
                id: u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]),
                sig: raw[4..].to_vec(),
            });
        }
        if sigs.is_empty() {
            return Err("the note has no signature".into());
        }
        for (i, s) in sigs.iter().enumerate() {
            if sigs[..i].iter().any(|o| o.name == s.name && o.id == s.id) {
                return Err("a key name and key ID are repeated".into());
            }
        }
        Ok(Note {
            text: text.to_string(),
            sigs,
        })
    }

    pub fn render(&self) -> String {
        let mut o = self.text.clone();
        o.push('\n');
        for s in &self.sigs {
            let mut raw = s.id.to_be_bytes().to_vec();
            raw.extend_from_slice(&s.sig);
            let _ = writeln!(o, "{DASH}{} {}", s.name, b64_encode(&raw));
        }
        o
    }

    /// Check the signatures against `known`. Returns the names of the known
    /// keys that signed; refuses the note when a known key's signature fails
    /// or no known key signed.
    pub fn verify(&self, known: &[Vkey]) -> Result<Vec<String>, String> {
        let mut good = Vec::new();
        for s in &self.sigs {
            let Some(k) = known.iter().find(|k| k.name == s.name && k.id == s.id) else {
                continue; // unknown keys are ignored
            };
            let ok = k.kind == ED25519
                && flynnos_sextant::card::verify_ed25519(&k.key, self.text.as_bytes(), &s.sig);
            if !ok {
                return Err(format!("the signature by {} does not verify", s.name));
            }
            good.push(s.name.clone());
        }
        if good.is_empty() {
            return Err("no signature by a known key".into());
        }
        Ok(good)
    }
}

// ---------------------------------------------------------------- checkpoints

/// A checkpoint's note text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    pub origin: String,
    pub size: u64,
    pub root: [u8; 32],
    /// Extension lines, each non-empty.
    pub ext: Vec<String>,
}

impl Checkpoint {
    /// The note text: origin, size, root, extension lines, each ending in a
    /// newline.
    pub fn body(&self) -> String {
        let mut o = format!(
            "{}\n{}\n{}\n",
            self.origin,
            self.size,
            b64_encode(&self.root)
        );
        for e in &self.ext {
            o.push_str(e);
            o.push('\n');
        }
        o
    }

    pub fn parse_body(text: &str) -> Result<Checkpoint, String> {
        let body = text
            .strip_suffix('\n')
            .ok_or("the checkpoint does not end in a newline")?;
        let lines: Vec<&str> = body.split('\n').collect();
        if lines.len() < 3 {
            return Err("a checkpoint has at least three lines".into());
        }
        if lines.iter().any(|l| l.is_empty()) {
            return Err("a checkpoint line is empty".into());
        }
        let origin = lines[0];
        if !valid_name(origin) {
            return Err("the origin line is not a valid key name".into());
        }
        let s = lines[1];
        if !s.bytes().all(|b| b.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0')) {
            return Err("the tree size is not a plain decimal number".into());
        }
        let size: u64 = s.parse().map_err(|_| "the tree size is too large")?;
        let root: [u8; 32] = b64_decode(lines[2])
            .and_then(|r| r.try_into().ok())
            .ok_or("the root hash is not 32 bytes of canonical base64")?;
        Ok(Checkpoint {
            origin: origin.to_string(),
            size,
            root,
            ext: lines[3..].iter().map(|l| (*l).to_string()).collect(),
        })
    }

    /// Sign as the log: one Ed25519 signature line by a key named after the
    /// origin. Returns the whole signed note.
    pub fn sign(&self, key: &flynnos_sextant::card::CardKey) -> Result<String, String> {
        let text = self.body();
        let sig = key
            .sign_note(&text)
            .ok_or("this text may not be signed with the card key")?;
        Ok(Note {
            text,
            sigs: vec![SigLine {
                name: self.origin.clone(),
                id: key_id(&self.origin, ED25519, key.public_key()),
                sig: sig.to_vec(),
            }],
        }
        .render())
    }

    /// Parse a signed checkpoint and check it against `known`: some known
    /// key named after the origin must have signed it.
    pub fn open(note: &str, known: &[Vkey]) -> Result<Checkpoint, String> {
        let n = Note::parse(note)?;
        let cp = Checkpoint::parse_body(&n.text)?;
        let signed = n.verify(known)?;
        if !signed.contains(&cp.origin) {
            return Err("no known key named after the origin signed it".into());
        }
        Ok(cp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flynnos_sextant::card::{CardKey, Seed};

    fn h(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// The reference definition of RFC 6962 section 2.1, recursive.
    fn mth(leaves: &[Vec<u8>]) -> [u8; 32] {
        match leaves.len() {
            0 => sha256(b""),
            1 => leaf_hash(&leaves[0]),
            n => {
                let mut k = 1;
                while k * 2 < n {
                    k *= 2;
                }
                node_hash(&mth(&leaves[..k]), &mth(&leaves[k..]))
            }
        }
    }

    /// The RFC 6962 test inputs and roots (the vectors the Certificate
    /// Transparency reference code and transparency-dev/merkle use).
    #[test]
    fn rfc6962_root_vectors() {
        let leaves: Vec<Vec<u8>> = [
            "",
            "00",
            "10",
            "2021",
            "3031",
            "40414243",
            "5051525354555657",
            "606162636465666768696a6b6c6d6e6f",
        ]
        .iter()
        .map(|s| h(s))
        .collect();
        let roots = [
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "6e340b9cffb37a989ca544e6bb780a2c78901d3fb33738768511a30617afa01d",
            "fac54203e7cc696cf0dfcb42c92a1d9dbaf70ad9e621f4bd8d98662f00e3c125",
            "aeb6bcfe274b70a14fb067a5e5578264db0fa9b51af5e0ba159158f329e06e77",
            "d37ee418976dd95753c1c73862b9398fa2a2cf9b4ff0fdfe8b30cd95209614b7",
            "4e3bbb1f7b478dcfe71fb631631519a3bca12c9aefca1612bfce4c13a86264d4",
            "76e67dadbcdf1e10e1b74ddc608abd2f98dfb16fbce75277b5232a127f2087ef",
            "ddb89be403809e325750d3d263cd78929c2942b7942a34b77e122c9594a74c8c",
            "5dc9da79a70659a9ad559cb701ded9a2ab9d823aad2f4960cfe370eff4604328",
        ];
        let mut t = Tree::new();
        assert_eq!(hex(&t.root()), roots[0]);
        for (i, l) in leaves.iter().enumerate() {
            t.push(l);
            assert_eq!(t.size(), i as u64 + 1);
            assert_eq!(hex(&t.root()), roots[i + 1], "size {}", i + 1);
        }
    }

    #[test]
    fn the_incremental_tree_matches_the_recursive_definition() {
        let leaves: Vec<Vec<u8>> = (0u32..70).map(|i| i.to_be_bytes().to_vec()).collect();
        let mut t = Tree::new();
        for n in 0..leaves.len() {
            assert_eq!(t.root(), mth(&leaves[..n]), "size {n}");
            t.push(&leaves[n]);
        }
    }

    /// c2sp.org/signed-note, "Example": this vkey verifies this note.
    const SPEC_VKEY: &str = "example.com/foo+530d903a+AekyeRrm56hApGFkyQR4ZCbV54Id2LKaANYcrnKv3U2k";
    const SPEC_NOTE: &str = "This is an example message.\n\n\u{2014} example.com/foo Uw2QOkn8srV1yJGh2VYRlL1Tnagv1YEq6TfXppzi2ONncAlTgK7Ztg1ERYNZXsYjOBH3mFXmRKuwHjG1Yu72IneyaQM=\n";

    #[test]
    fn the_signed_note_spec_example_verifies() {
        let k = Vkey::parse(SPEC_VKEY).unwrap();
        assert_eq!(k.name, "example.com/foo");
        assert_eq!(k.id, 0x530d_903a);
        assert_eq!(k.kind, ED25519);
        assert_eq!(k.render(), SPEC_VKEY);
        let n = Note::parse(SPEC_NOTE).unwrap();
        assert_eq!(n.text, "This is an example message.\n");
        assert_eq!(n.render(), SPEC_NOTE);
        assert_eq!(
            n.verify(std::slice::from_ref(&k)).unwrap(),
            vec!["example.com/foo"]
        );

        // one changed byte in the text fails, unknown keys alone fail
        let bad = SPEC_NOTE.replace("example message", "example massage");
        assert!(
            Note::parse(&bad)
                .unwrap()
                .verify(std::slice::from_ref(&k))
                .is_err()
        );
        let other = Vkey::ed25519("example.com/bar", &[9; 32]);
        assert_eq!(
            n.verify(&[other]).unwrap_err(),
            "no signature by a known key"
        );
        // a vkey whose id does not match its key is refused
        assert!(
            Vkey::parse("example.com/foo+530d903b+AekyeRrm56hApGFkyQR4ZCbV54Id2LKaANYcrnKv3U2k")
                .is_err()
        );
    }

    /// c2sp.org/tlog-checkpoint: the spec's example parses and renders back
    /// byte for byte.
    #[test]
    fn the_tlog_checkpoint_spec_example_round_trips() {
        let note = "example.com/behind-the-sofa\n20852163\nCsUYapGGPo4dkMgIAUqom/Xajj7h2fB2MPA3j2jxq2I=\n\n\u{2014} example.com/behind-the-sofa Az3grlgtzPICa5OS8npVmf1Myq/5IZniMp+ZJurmRDeOoRDe4URYN7u5/Zhcyv2q1gGzGku9nTo+zyWE+xeMcTOAYQ8=\n";
        let n = Note::parse(note).unwrap();
        assert_eq!(n.render(), note);
        assert_eq!(n.sigs[0].name, "example.com/behind-the-sofa");
        assert_eq!(n.sigs[0].id, 0x033d_e0ae);
        assert_eq!(n.sigs[0].sig.len(), 64);
        let cp = Checkpoint::parse_body(&n.text).unwrap();
        assert_eq!(cp.origin, "example.com/behind-the-sofa");
        assert_eq!(cp.size, 20_852_163);
        assert!(cp.ext.is_empty());
        assert_eq!(cp.body(), n.text);
    }

    #[test]
    fn malformed_checkpoints_and_notes_are_refused() {
        let root = b64_encode(&[0u8; 32]);
        for body in [
            format!("o\n01\n{root}\n"),
            format!("o\n-1\n{root}\n"),
            format!("o\n1\n{root}"),
            format!("o\n1\n{root}\n\n"),
            "o\n1\n".to_string(),
            format!("has space\n1\n{root}\n"),
            format!("a+b\n1\n{root}\n"),
            "o\n1\nAAAA\n".to_string(),
            // non-canonical base64 (the last digit's spare bits set)
            format!("o\n1\n{}B=\n", &root[..42]),
            format!("o\n99999999999999999999999\n{root}\n"),
        ] {
            assert!(Checkpoint::parse_body(&body).is_err(), "{body:?}");
        }
        assert_eq!(
            Checkpoint::parse_body(&format!("o\n0\n{root}\n"))
                .unwrap()
                .size,
            0
        );
        for note in [
            "text\n",
            "text\n\n",
            "text\n\n- k AAAAAAAA\n",
            "text\n\n\u{2014} k AAAA\n",
            "text\n\n\u{2014} k AAAAAAAA",
            "te\u{7}xt\n\n\u{2014} k AAAAAAAA\n",
            "text\n\n\u{2014} k AAAAAAAA\n\u{2014} k AAAAAAAA\n",
        ] {
            assert!(Note::parse(note).is_err(), "{note:?}");
        }
    }

    #[test]
    fn a_checkpoint_signed_with_a_synthetic_key_verifies_and_nothing_else_does() {
        let key = CardKey::from_seed(&Seed::from_bytes([0x5a; 32])).unwrap();
        let cp = Checkpoint {
            origin: "synthetic.example/disc".into(),
            size: 7,
            root: [3; 32],
            ext: vec!["time 1".into(), "skills sha256:00".into()],
        };
        let signed = cp.sign(&key).unwrap();
        let vk = Vkey::ed25519("synthetic.example/disc", key.public_key());
        assert_eq!(Vkey::parse(&vk.render()).unwrap(), vk);
        assert_eq!(
            Checkpoint::open(&signed, std::slice::from_ref(&vk)).unwrap(),
            cp
        );

        // a changed extension line breaks the signature
        let forged = signed.replace("time 1", "time 2");
        assert!(Checkpoint::open(&forged, std::slice::from_ref(&vk)).is_err());
        // another key of the same name is unknown, so nothing verifies
        let other = CardKey::from_seed(&Seed::from_bytes([0x5b; 32])).unwrap();
        let vk2 = Vkey::ed25519("synthetic.example/disc", other.public_key());
        assert!(Checkpoint::open(&signed, &[vk2]).is_err());
        // a key under another name is not the log's
        let mut renamed = cp.clone();
        renamed.origin = "synthetic.example/other".into();
        let s2 = renamed.sign(&key).unwrap();
        assert!(Checkpoint::open(&s2, &[vk]).is_err());
    }
}
