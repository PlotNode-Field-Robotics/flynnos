//! The signed anchor card (spec section 7): field order, canonical bytes,
//! Ed25519 signature, key id, and the 2048-byte cap.
//!
//! A card is built only from server-computed values, owner config and a
//! [`crate::rules::RuleSource`]; this module never sees item text. The
//! signature covers `"flynnos-card/1\n"` followed by the RFC 8785 canonical
//! text of the card without its `sig` field. Ed25519 is deterministic, so the
//! same card and key always give the same signature.
//!
//! Building and canonical bytes need no key. Signing and verifying need the
//! `sign` feature (on by default), which pulls in `ring`.

use crate::b64;
use crate::ojson::Ordered;
use crate::rules::{RuleRow, rules_v, sort_rules};
use flynnos_items::canon;
use serde_json::{Value, json};
use std::fmt;

/// The `card` field value, and the first line of the signed bytes.
pub const CARD_TAG: &str = "flynnos-card/1";
/// Domain prefix put before the canonical text when signing.
pub const DOMAIN_PREFIX: &str = "flynnos-card/1\n";
/// The canonical card, signature included, never exceeds this many bytes.
pub const MAX_CARD_BYTES: usize = 2048;
/// At most this many rules ride on the card.
pub const MAX_RULES_TOP: usize = 5;
/// Rule text on the card is cut to this many characters.
pub const RULE_TOP_TEXT_CHARS: usize = 80;

/// The card's field order (the text mirror and the docs use it; the signed
/// bytes are key-sorted by the canonical form).
pub const FIELD_ORDER: [&str; 13] = [
    "card",
    "kid",
    "t",
    "marker",
    "session",
    "actor",
    "goal",
    "focus",
    "rules_v",
    "rules_top",
    "checkpoint",
    "safe",
    "sig",
];

/// `health.safe` as carried on the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardSafe {
    Yes,
    Partial,
    No,
}

impl CardSafe {
    pub fn as_str(self) -> &'static str {
        match self {
            CardSafe::Yes => "yes",
            CardSafe::Partial => "partial",
            CardSafe::No => "no",
        }
    }
}

/// Everything a card is made of. All fields come from the trust boundary in
/// spec section 3.4.
#[derive(Debug, Clone)]
pub struct CardInput<'a> {
    /// Milliseconds since the epoch.
    pub t: u64,
    pub marker: &'a str,
    pub session: Option<&'a str>,
    pub actor: Option<&'a str>,
    /// Owner-config goal text.
    pub goal: &'a str,
    /// An item id only, never a title.
    pub focus: Option<&'a str>,
    /// All rules, any order; `rules_v` covers all of them, `rules_top` the
    /// first five in block order.
    pub rules: &'a [RuleRow],
    /// `null` until the later checkpoint work.
    pub checkpoint: Option<&'a str>,
    pub safe: CardSafe,
}

/// Why a card could not be built, signed or verified. No variant carries key
/// material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardError {
    /// Even with no rules the card is over [`MAX_CARD_BYTES`].
    TooLarge,
    /// Verify: no usable `sig` field.
    NoSignature,
    /// Verify: the `card` tag is not [`CARD_TAG`].
    WrongTag,
    /// Verify: `kid` does not match the public key.
    KidMismatch,
    /// Verify: the signature does not match.
    BadSignature,
}

impl fmt::Display for CardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CardError::TooLarge => "card is larger than the cap",
            CardError::NoSignature => "card has no signature",
            CardError::WrongTag => "card tag is wrong",
            CardError::KidMismatch => "card kid does not match the key",
            CardError::BadSignature => "card signature does not verify",
        })
    }
}

impl std::error::Error for CardError {}

/// `"k-"` plus the first 8 hex of the SHA-256 of the public key bytes.
pub fn kid_of(public_key: &[u8]) -> String {
    let h = canon::sha256_hex(public_key);
    format!("k-{}", &h[..8])
}

/// A built card. `sig` is `None` for an unsigned card (no key available).
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    kid: Option<String>,
    t: u64,
    marker: String,
    session: Option<String>,
    actor: Option<String>,
    goal: String,
    focus: Option<String>,
    rules_v: String,
    rules_top: Vec<String>,
    checkpoint: Option<String>,
    safe: CardSafe,
    sig: Option<String>,
}

fn opt(v: &Option<String>) -> Value {
    v.as_ref().map_or(Value::Null, |s| json!(s))
}

impl Card {
    fn assemble(input: &CardInput<'_>, n_top: usize, kid: Option<String>) -> Card {
        let mut rows = input.rules.to_vec();
        sort_rules(&mut rows);
        Card {
            kid,
            t: input.t,
            marker: input.marker.to_string(),
            session: input.session.map(String::from),
            actor: input.actor.map(String::from),
            goal: input.goal.to_string(),
            focus: input.focus.map(String::from),
            rules_v: rules_v(input.rules),
            rules_top: rows
                .iter()
                .take(n_top)
                .map(|r| r.card_line(RULE_TOP_TEXT_CHARS))
                .collect(),
            checkpoint: input.checkpoint.map(String::from),
            safe: input.safe,
            sig: None,
        }
    }

    /// Build with the most rules (up to five) that keep the canonical card
    /// within the cap; rules are dropped from the end. `sign` fills `sig`.
    #[allow(clippy::type_complexity)]
    fn fit(
        input: &CardInput<'_>,
        kid: Option<String>,
        sign: Option<&dyn Fn(&[u8]) -> String>,
    ) -> Result<Card, CardError> {
        Card::fit_top(input, kid, sign, MAX_RULES_TOP)
    }

    /// [`Card::fit`] with at most `cap` rules in `rules_top` (a small brief
    /// asks for none; the card is still whole and, if a key is loaded,
    /// signed over what it carries).
    #[allow(clippy::type_complexity)]
    fn fit_top(
        input: &CardInput<'_>,
        kid: Option<String>,
        sign: Option<&dyn Fn(&[u8]) -> String>,
        cap: usize,
    ) -> Result<Card, CardError> {
        let most = input.rules.len().min(MAX_RULES_TOP).min(cap);
        for n in (0..=most).rev() {
            let mut c = Card::assemble(input, n, kid.clone());
            if let Some(s) = sign {
                c.sig = Some(s(&c.signing_bytes()));
            }
            if c.card_fits() {
                return Ok(c);
            }
        }
        Err(CardError::TooLarge)
    }

    /// An unsigned card with at most `cap` rules in `rules_top` (FT-887).
    pub fn build_unsigned_top(input: &CardInput<'_>, cap: usize) -> Result<Card, CardError> {
        Card::fit_top(input, None, None, cap)
    }

    /// A signed card with at most `cap` rules in `rules_top` (FT-887).
    #[cfg(feature = "sign")]
    pub fn build_signed_top(
        input: &CardInput<'_>,
        key: &CardKey,
        cap: usize,
    ) -> Result<Card, CardError> {
        let f = |bytes: &[u8]| key.sign_b64(bytes);
        Card::fit_top(input, Some(key.kid().to_string()), Some(&f), cap)
    }

    /// An unsigned card: `kid` and `sig` are `null`.
    pub fn build_unsigned(input: &CardInput<'_>) -> Result<Card, CardError> {
        Card::fit(input, None, None)
    }

    /// A signed card.
    #[cfg(feature = "sign")]
    pub fn build_signed(input: &CardInput<'_>, key: &CardKey) -> Result<Card, CardError> {
        let f = |bytes: &[u8]| key.sign_b64(bytes);
        Card::fit(input, Some(key.kid().to_string()), Some(&f))
    }

    /// The card as JSON with all thirteen fields (`sig` is `null` when
    /// unsigned).
    pub fn to_value(&self) -> Value {
        json!({
            "card": CARD_TAG,
            "kid": opt(&self.kid),
            "t": self.t,
            "marker": self.marker,
            "session": opt(&self.session),
            "actor": opt(&self.actor),
            "goal": self.goal,
            "focus": opt(&self.focus),
            "rules_v": self.rules_v,
            "rules_top": self.rules_top,
            "checkpoint": opt(&self.checkpoint),
            "safe": self.safe.as_str(),
            "sig": opt(&self.sig),
        })
    }

    /// The card with keys in [`FIELD_ORDER`], for the text mirror.
    pub fn to_ordered(&self) -> Ordered {
        let v = self.to_value();
        let mut o = Ordered::new();
        for k in FIELD_ORDER {
            o.push(k, v[k].clone());
        }
        o
    }

    /// The bytes that are signed: the domain prefix plus the canonical text
    /// of the card without `sig`.
    pub fn signing_bytes(&self) -> Vec<u8> {
        let mut v = self.to_value();
        if let Some(m) = v.as_object_mut() {
            m.remove("sig");
        }
        signing_bytes_of(&v)
    }

    /// Length of the canonical card including `sig`.
    pub fn canonical_len(&self) -> usize {
        canon::canonical(&self.to_value()).len()
    }

    /// True when the canonical card, signature included, is within the cap.
    pub fn card_fits(&self) -> bool {
        self.canonical_len() <= MAX_CARD_BYTES
    }

    pub fn kid(&self) -> Option<&str> {
        self.kid.as_deref()
    }
    pub fn sig(&self) -> Option<&str> {
        self.sig.as_deref()
    }
    pub fn rules_v(&self) -> &str {
        &self.rules_v
    }
    pub fn rules_top(&self) -> &[String] {
        &self.rules_top
    }
    pub fn is_signed(&self) -> bool {
        self.sig.is_some()
    }

    /// Verify this card against a public key.
    #[cfg(feature = "sign")]
    pub fn verify(&self, public_key: &[u8]) -> Result<(), CardError> {
        verify_value(&self.to_value(), public_key)
    }
}

fn signing_bytes_of(without_sig: &Value) -> Vec<u8> {
    let mut b = DOMAIN_PREFIX.as_bytes().to_vec();
    b.extend_from_slice(canon::canonical(without_sig).as_bytes());
    b
}

/// Verify a card given as JSON (for example one read back from `card.json`)
/// against `public_key`. Any change to any field fails.
#[cfg(feature = "sign")]
pub fn verify_value(card: &Value, public_key: &[u8]) -> Result<(), CardError> {
    use ring::signature::{ED25519, UnparsedPublicKey};
    let mut v = card.clone();
    let obj = v.as_object_mut().ok_or(CardError::NoSignature)?;
    let sig = match obj.remove("sig") {
        Some(Value::String(s)) => s,
        _ => return Err(CardError::NoSignature),
    };
    if obj.get("card").and_then(Value::as_str) != Some(CARD_TAG) {
        return Err(CardError::WrongTag);
    }
    if let Some(Value::String(k)) = obj.get("kid")
        && *k != kid_of(public_key)
    {
        return Err(CardError::KidMismatch);
    }
    let raw = b64::decode(&sig).ok_or(CardError::BadSignature)?;
    UnparsedPublicKey::new(&ED25519, public_key)
        .verify(&signing_bytes_of(&v), &raw)
        .map_err(|_| CardError::BadSignature)
}

/// A 32-byte Ed25519 seed. It never prints: `Debug` and `Display` both show
/// a fixed placeholder.
pub struct Seed([u8; 32]);

/// A seed that was not 32 bytes of valid base64. Carries no input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeedError;

impl fmt::Display for SeedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("seed must be 32 bytes, standard base64")
    }
}

impl std::error::Error for SeedError {}

impl Seed {
    pub fn from_bytes(b: [u8; 32]) -> Seed {
        Seed(b)
    }

    /// Parse the stored form (standard base64 of 32 bytes).
    pub fn from_b64(text: &str) -> Result<Seed, SeedError> {
        let raw = b64::decode(text.trim()).ok_or(SeedError)?;
        let arr: [u8; 32] = raw.try_into().map_err(|_| SeedError)?;
        Ok(Seed(arr))
    }

    /// The stored form. Only the secret store should call this.
    pub fn expose_b64(&self) -> String {
        b64::encode(&self.0)
    }
}

impl fmt::Debug for Seed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Seed(<redacted>)")
    }
}

impl fmt::Display for Seed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// The signing key held in memory. Debug shows only the key id.
#[cfg(feature = "sign")]
pub struct CardKey {
    pair: ring::signature::Ed25519KeyPair,
    public: [u8; 32],
    kid: String,
}

#[cfg(feature = "sign")]
impl CardKey {
    /// Load the key from a seed. The seed is not kept.
    pub fn from_seed(seed: &Seed) -> Result<CardKey, SeedError> {
        use ring::signature::{Ed25519KeyPair, KeyPair};
        let pair = Ed25519KeyPair::from_seed_unchecked(&seed.0).map_err(|_| SeedError)?;
        let public: [u8; 32] = pair
            .public_key()
            .as_ref()
            .try_into()
            .map_err(|_| SeedError)?;
        let kid = kid_of(&public);
        Ok(CardKey { pair, public, kid })
    }

    pub fn kid(&self) -> &str {
        &self.kid
    }

    pub fn public_key(&self) -> &[u8; 32] {
        &self.public
    }

    /// The public key as standard base64.
    pub fn public_key_b64(&self) -> String {
        b64::encode(&self.public)
    }

    fn sign_b64(&self, bytes: &[u8]) -> String {
        b64::encode(self.pair.sign(bytes).as_ref())
    }

    /// Sign the text of a C2SP signed note (the custody checkpoints, FT-201)
    /// with the same key. Refused for text that starts with the card's
    /// domain prefix, so a note signature can never stand in for a card's.
    pub fn sign_note(&self, text: &str) -> Option<[u8; 64]> {
        if text.starts_with(DOMAIN_PREFIX) {
            return None;
        }
        self.pair.sign(text.as_bytes()).as_ref().try_into().ok()
    }
}

/// Check an Ed25519 signature (RFC 8032) over `msg` with a raw 32-byte
/// public key: what a signed-note reader needs, without its own crypto
/// dependency.
#[cfg(feature = "sign")]
pub fn verify_ed25519(public_key: &[u8], msg: &[u8], sig: &[u8]) -> bool {
    use ring::signature::{ED25519, UnparsedPublicKey};
    UnparsedPublicKey::new(&ED25519, public_key)
        .verify(msg, sig)
        .is_ok()
}

#[cfg(feature = "sign")]
impl fmt::Debug for CardKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CardKey {{ kid: {:?} }}", self.kid)
    }
}

#[cfg(feature = "sign")]
impl fmt::Display for CardKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "card key {}", self.kid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{OwnerToken, Provenance, RuleStrength};

    fn rule(i: usize, s: RuleStrength, len: usize) -> RuleRow {
        RuleRow::from_owner(
            &Provenance::Owner(OwnerToken::new()),
            &format!("RL-{i}"),
            s,
            "all",
            &"x".repeat(len),
            "F-0",
        )
        .unwrap()
    }

    fn input<'a>(rules: &'a [RuleRow], goal: &'a str) -> CardInput<'a> {
        CardInput {
            t: 1_796_800_000_000,
            marker: "m:1254",
            session: Some("s-17-k3p9"),
            actor: Some("desk-a"),
            goal,
            focus: Some("PJ-2"),
            rules,
            checkpoint: None,
            safe: CardSafe::Partial,
        }
    }

    #[test]
    fn field_order_is_the_spec_order() {
        let c = Card::build_unsigned(&input(&[], "g")).unwrap();
        let o = c.to_ordered();
        let keys: Vec<&str> = o.keys().collect();
        assert_eq!(keys, FIELD_ORDER);
        let text = c.to_ordered().to_text();
        assert!(text.starts_with(r#"{"card":"flynnos-card/1","kid":null,"t":1796800000000,"marker":"m:1254","session":"s-17-k3p9","actor":"desk-a","goal":"g","focus":"PJ-2","rules_v":"r-4f53cda1","rules_top":[],"checkpoint":null,"safe":"partial","sig":null}"#), "{text}");
    }

    #[test]
    fn signing_bytes_are_prefix_plus_jcs_without_sig() {
        let c = Card::build_unsigned(&input(&[], "g")).unwrap();
        let expect = concat!(
            "flynnos-card/1\n",
            r#"{"actor":"desk-a","card":"flynnos-card/1","checkpoint":null,"focus":"PJ-2","goal":"g","kid":null,"marker":"m:1254","rules_top":[],"rules_v":"r-4f53cda1","safe":"partial","session":"s-17-k3p9","t":1796800000000}"#
        );
        assert_eq!(c.signing_bytes(), expect.as_bytes());
    }

    #[test]
    fn rules_top_is_first_five_in_block_order_cut_to_80() {
        let rows: Vec<RuleRow> = (1..=7)
            .map(|i| {
                rule(
                    i,
                    if i == 7 {
                        RuleStrength::Safety
                    } else {
                        RuleStrength::Must
                    },
                    300,
                )
            })
            .collect();
        let c = Card::build_unsigned(&input(&rows, "g")).unwrap();
        assert_eq!(c.rules_top().len(), 5);
        assert!(c.rules_top()[0].starts_with("RL-7 "));
        assert_eq!(c.rules_top()[0].chars().count(), 5 + 80);
        assert_eq!(c.rules_top()[1], format!("RL-1 {}", "x".repeat(80)));
        // rules_v covers all seven rules, not only the five shown.
        assert_eq!(c.rules_v(), rules_v(&rows));
    }

    #[test]
    fn rules_are_dropped_from_the_end_until_it_fits() {
        let rows: Vec<RuleRow> = (1..=5).map(|i| rule(i, RuleStrength::Must, 300)).collect();
        let base = Card::build_unsigned(&input(&[], ""))
            .unwrap()
            .canonical_len();
        let goal = "a".repeat(MAX_CARD_BYTES - base - 200);
        let c = Card::build_unsigned(&input(&rows, &goal)).unwrap();
        assert_eq!(c.rules_top().len(), 2, "two 88-byte lines fit in 200");
        assert!(c.card_fits());
        assert_eq!(c.rules_top()[0], format!("RL-1 {}", "x".repeat(80)));
    }

    #[test]
    fn too_large_even_with_no_rules_is_an_error() {
        let goal = "a".repeat(3000);
        assert_eq!(
            Card::build_unsigned(&input(&[], &goal)).unwrap_err(),
            CardError::TooLarge
        );
    }

    #[test]
    fn seed_text_round_trip_and_never_prints() {
        let seed = Seed::from_bytes([0x07; 32]);
        let b = seed.expose_b64();
        assert_eq!(Seed::from_b64(&b).unwrap().expose_b64(), b);
        assert!(Seed::from_b64("AAAA").is_err());
        assert!(Seed::from_b64("not base64!").is_err());
    }

    fn leaks(out: &str) -> bool {
        let b = b64::encode(&[0x07; 32]);
        out.contains(&b) || out.contains("0707") || out.contains("7, 7") || out.contains("[7")
    }

    #[test]
    fn seed_never_appears_in_debug_or_display() {
        let seed = Seed::from_bytes([0x07; 32]);
        let outs = [
            format!("{seed:?}"),
            format!("{seed:#?}"),
            format!("{seed}"),
            format!("{:?}", SeedError),
            format!("{}", SeedError),
            format!("{:?}", CardError::BadSignature),
        ];
        for o in &outs {
            assert!(!leaks(o), "{o}");
        }
        assert_eq!(format!("{seed:?}"), "Seed(<redacted>)");
    }

    #[cfg(feature = "sign")]
    mod signing {
        use super::*;

        fn hex(s: &str) -> Vec<u8> {
            (0..s.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
                .collect()
        }

        fn test_key() -> CardKey {
            CardKey::from_seed(&Seed::from_bytes([0x07; 32])).unwrap()
        }

        /// RFC 8032 section 7.1, test 1: pins the primitive.
        #[test]
        fn ring_matches_rfc8032_vector_1() {
            let seed: [u8; 32] =
                hex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
                    .try_into()
                    .unwrap();
            let k = CardKey::from_seed(&Seed::from_bytes(seed)).unwrap();
            assert_eq!(
                k.public_key().as_slice(),
                hex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
            );
            assert_eq!(
                b64::decode(&k.sign_b64(b"")).unwrap(),
                hex(
                    "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
                )
            );
        }

        #[test]
        fn note_signatures_verify_and_never_cover_card_bytes() {
            let k = test_key();
            let sig = k.sign_note("synthetic.example/log\n1\n").unwrap();
            assert!(verify_ed25519(
                k.public_key(),
                b"synthetic.example/log\n1\n",
                &sig
            ));
            assert!(!verify_ed25519(
                k.public_key(),
                b"synthetic.example/log\n2\n",
                &sig
            ));
            assert!(k.sign_note("flynnos-card/1\n{}").is_none());
        }

        #[test]
        fn kid_format() {
            let k = test_key();
            let kid = k.kid();
            assert!(kid.starts_with("k-") && kid.len() == 10, "{kid}");
            assert!(
                kid[2..]
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
            assert_eq!(kid, kid_of(k.public_key()));
        }

        #[test]
        fn sign_verify_and_deterministic() {
            let k = test_key();
            let rows = [rule(1, RuleStrength::Safety, 40)];
            let a = Card::build_signed(&input(&rows, "g"), &k).unwrap();
            let b = Card::build_signed(&input(&rows, "g"), &k).unwrap();
            assert_eq!(a, b);
            assert_eq!(a.kid(), Some(k.kid()));
            assert_eq!(b64::decode(a.sig().unwrap()).unwrap().len(), 64);
            a.verify(k.public_key()).unwrap();
            verify_value(&a.to_value(), k.public_key()).unwrap();
        }

        #[test]
        fn tamper_fails() {
            let k = test_key();
            let a = Card::build_signed(&input(&[], "g"), &k).unwrap();
            for (field, val) in [
                ("goal", json!("h")),
                ("marker", json!("m:1255")),
                ("safe", json!("yes")),
                ("t", json!(1)),
                ("rules_v", json!("r-00000000")),
                ("rules_top", json!(["RL-1 injected"])),
            ] {
                let mut v = a.to_value();
                v[field] = val;
                assert_eq!(
                    verify_value(&v, k.public_key()),
                    Err(CardError::BadSignature),
                    "{field}"
                );
            }
            // A flipped signature byte.
            let mut raw = b64::decode(a.sig().unwrap()).unwrap();
            raw[10] ^= 1;
            let mut v = a.to_value();
            v["sig"] = json!(b64::encode(&raw));
            assert_eq!(
                verify_value(&v, k.public_key()),
                Err(CardError::BadSignature)
            );
            // Wrong key, wrong tag, no signature, wrong kid.
            let other = CardKey::from_seed(&Seed::from_bytes([0x08; 32])).unwrap();
            assert!(a.verify(other.public_key()).is_err());
            let mut v = a.to_value();
            v["card"] = json!("flynnos-card/2");
            assert_eq!(verify_value(&v, k.public_key()), Err(CardError::WrongTag));
            let un = Card::build_unsigned(&input(&[], "g")).unwrap();
            assert_eq!(un.verify(k.public_key()), Err(CardError::NoSignature));
            let mut v = a.to_value();
            v["kid"] = json!("k-00000000");
            assert_eq!(
                verify_value(&v, k.public_key()),
                Err(CardError::KidMismatch)
            );
        }

        #[test]
        fn five_long_rules_signed_fit_the_cap() {
            let k = test_key();
            let rows: Vec<RuleRow> = (1..=5).map(|i| rule(i, RuleStrength::Must, 300)).collect();
            let c = Card::build_signed(&input(&rows, "g"), &k).unwrap();
            assert_eq!(c.rules_top().len(), 5);
            assert!(c.canonical_len() <= MAX_CARD_BYTES, "{}", c.canonical_len());
            c.verify(k.public_key()).unwrap();
        }

        #[test]
        fn signed_truncation_still_verifies_and_fits() {
            let k = test_key();
            let rows: Vec<RuleRow> = (1..=5).map(|i| rule(i, RuleStrength::Must, 300)).collect();
            let base = Card::build_signed(&input(&[], ""), &k)
                .unwrap()
                .canonical_len();
            let goal = "a".repeat(MAX_CARD_BYTES - base - 200);
            let c = Card::build_signed(&input(&rows, &goal), &k).unwrap();
            assert_eq!(c.rules_top().len(), 2);
            assert!(c.canonical_len() <= MAX_CARD_BYTES);
            c.verify(k.public_key()).unwrap();
        }

        #[test]
        fn seed_never_appears_in_key_debug_or_display() {
            let k = test_key();
            for o in [format!("{k:?}"), format!("{k:#?}"), format!("{k}")] {
                assert!(!leaks(&o), "{o}");
            }
            let c = Card::build_signed(&input(&[], "g"), &k).unwrap();
            assert!(!leaks(&format!("{c:?}")));
            assert!(!leaks(&c.to_ordered().to_text()));
        }
    }
}
