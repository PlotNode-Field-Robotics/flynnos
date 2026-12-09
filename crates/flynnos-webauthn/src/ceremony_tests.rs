//! End-to-end ceremonies against the software authenticator (synthetic keys).

use crate::b64;
use crate::challenge::{ChallengeBook, Purpose};
use crate::error::Error;
use crate::fixture::{self, Fixture, StoredKey};
use crate::synth::{Authenticator, Fmt};
use crate::verify::*;

const RP_ID: &str = "portal.example.test";
const ORIGIN: &str = "https://portal.example.test";

fn rp() -> RelyingParty {
    RelyingParty::new(RP_ID, ORIGIN).unwrap()
}

/// Issue a challenge; returns its id and raw bytes.
fn begin(book: &mut ChallengeBook, purpose: Purpose, binding: &str, n: u8) -> (String, Vec<u8>) {
    let mut random = [n; 48];
    random[0] = n;
    random[16] = n.wrapping_add(1);
    let i = book.issue(&random, purpose, binding, 1000);
    (i.id, b64::decode(&i.challenge_b64).unwrap())
}

fn register(a: &Authenticator, fmt: Fmt) -> Result<Registered, Error> {
    let mut book = ChallengeBook::default();
    let (id, ch) = begin(&mut book, Purpose::Register, "link1", 1);
    let r = a.register(&rp(), &ch, fmt);
    verify_registration(
        &rp(),
        &mut book,
        2000,
        &RegistrationInput {
            challenge_id: &id,
            binding: "link1",
            client_data_json: &r.client_data_json,
            attestation_object: &r.attestation_object,
        },
    )
}

struct Signin {
    result: Result<VerifiedAssertion, Error>,
}

/// One sign-in with `a`, against a stored counter, at `now`.
fn signin_at(a: &mut Authenticator, stored_counter: u32, now: i64) -> Signin {
    let mut book = ChallengeBook::default();
    let (id, ch) = begin(&mut book, Purpose::SignIn, "", 7);
    let key = a.public_key();
    let cid = a.credential_id.clone();
    let x = a.assert(&rp(), &ch);
    Signin {
        result: verify_assertion(
            &rp(),
            &mut book,
            now,
            &AssertionInput {
                challenge_id: &id,
                purpose: Purpose::SignIn,
                binding: "",
                credential_id: &x.credential_id,
                authenticator_data: &x.authenticator_data,
                client_data_json: &x.client_data_json,
                signature: &x.signature,
            },
            &StoredCredential {
                credential_id: &cid,
                public_key: &key,
                counter: stored_counter,
            },
        ),
    }
}

fn signin(a: &mut Authenticator, stored_counter: u32) -> Result<VerifiedAssertion, Error> {
    signin_at(a, stored_counter, 2000).result
}

fn both() -> Vec<Authenticator> {
    vec![
        Authenticator::es256(b"cred-es256-0123456789"),
        Authenticator::ed25519(3, b"cred-ed25519-0123456789"),
    ]
}

#[test]
fn registration_none_and_self() {
    for a in both() {
        for fmt in [Fmt::None, Fmt::SelfPacked] {
            let r = register(&a, fmt).unwrap();
            assert_eq!(r.credential_id, a.credential_id);
            assert_eq!(r.public_key, a.public_key());
            assert_eq!(r.attestation == Attestation::None, fmt == Fmt::None);
        }
    }
}

#[test]
fn registration_refusals() {
    for mut a in both() {
        assert_eq!(
            register(&a, Fmt::PackedX5c).err(),
            Some(Error::UnsupportedAttestation)
        );
        a.sign_with_other_key = true;
        assert_eq!(
            register(&a, Fmt::SelfPacked).err(),
            Some(Error::BadSignature)
        );
        a.sign_with_other_key = false;
        a.uv = false;
        assert_eq!(register(&a, Fmt::None).err(), Some(Error::UserNotVerified));
        a.uv = true;
        a.origin_override = Some("https://evil.example.test".into());
        assert_eq!(register(&a, Fmt::None).err(), Some(Error::WrongOrigin));
        a.origin_override = None;
        a.rp_id_override = Some("evil.example.test".into());
        assert_eq!(register(&a, Fmt::None).err(), Some(Error::RpIdHash));
        a.rp_id_override = None;
        a.type_override = Some("webauthn.get".into());
        assert_eq!(register(&a, Fmt::None).err(), Some(Error::WrongType));
    }
}

#[test]
fn registration_needs_its_binding_and_purpose() {
    let a = Authenticator::ed25519(1, b"cred-ed25519-0123456789");
    let mut book = ChallengeBook::default();
    let (id, ch) = begin(&mut book, Purpose::Register, "link1", 1);
    let r = a.register(&rp(), &ch, Fmt::None);
    let input = |binding| RegistrationInput {
        challenge_id: &id,
        binding,
        client_data_json: &r.client_data_json,
        attestation_object: &r.attestation_object,
    };
    assert_eq!(
        verify_registration(&rp(), &mut book, 2000, &input("link2")).err(),
        Some(Error::ChallengeWrongBinding)
    );
    // burned by the wrong try
    assert_eq!(
        verify_registration(&rp(), &mut book, 2000, &input("link1")).err(),
        Some(Error::ChallengeUnknown)
    );
    // a sign-in challenge cannot register
    let (id2, ch2) = begin(&mut book, Purpose::SignIn, "link1", 9);
    let r2 = a.register(&rp(), &ch2, Fmt::None);
    let bad = RegistrationInput {
        challenge_id: &id2,
        binding: "link1",
        client_data_json: &r2.client_data_json,
        attestation_object: &r2.attestation_object,
    };
    assert_eq!(
        verify_registration(&rp(), &mut book, 2000, &bad).err(),
        Some(Error::ChallengeWrongPurpose)
    );
}

#[test]
fn good_sign_in_both_algorithms() {
    for mut a in both() {
        let v = signin(&mut a, 0).unwrap();
        assert_eq!(v.new_counter(), 1);
        assert_eq!(v.credential_id(), a.credential_id.as_slice());
        assert_eq!(v.purpose(), Purpose::SignIn);
    }
}

#[test]
fn replayed_challenge_is_refused() {
    let mut a = Authenticator::ed25519(1, b"cred-ed25519-0123456789");
    let mut book = ChallengeBook::default();
    let (id, ch) = begin(&mut book, Purpose::SignIn, "", 7);
    let key = a.public_key();
    let x = a.assert(&rp(), &ch);
    let go = |book: &mut ChallengeBook| {
        verify_assertion(
            &rp(),
            book,
            2000,
            &AssertionInput {
                challenge_id: &id,
                purpose: Purpose::SignIn,
                binding: "",
                credential_id: &x.credential_id,
                authenticator_data: &x.authenticator_data,
                client_data_json: &x.client_data_json,
                signature: &x.signature,
            },
            &StoredCredential {
                credential_id: &x.credential_id,
                public_key: &key,
                counter: 0,
            },
        )
        .map(|_| ())
    };
    assert_eq!(go(&mut book), Ok(()));
    assert_eq!(go(&mut book), Err(Error::ChallengeUnknown));
}

#[test]
fn a_different_challenge_is_refused() {
    let mut a = Authenticator::ed25519(1, b"cred-ed25519-0123456789");
    let mut book = ChallengeBook::default();
    let (id, _mine) = begin(&mut book, Purpose::SignIn, "", 7);
    let (_other_id, other) = begin(&mut book, Purpose::SignIn, "", 20);
    let key = a.public_key();
    let x = a.assert(&rp(), &other);
    let r = verify_assertion(
        &rp(),
        &mut book,
        2000,
        &AssertionInput {
            challenge_id: &id,
            purpose: Purpose::SignIn,
            binding: "",
            credential_id: &x.credential_id,
            authenticator_data: &x.authenticator_data,
            client_data_json: &x.client_data_json,
            signature: &x.signature,
        },
        &StoredCredential {
            credential_id: &x.credential_id,
            public_key: &key,
            counter: 0,
        },
    );
    assert_eq!(r.err(), Some(Error::ChallengeMismatch));
}

#[test]
fn expired_challenge_is_refused() {
    let mut a = Authenticator::ed25519(1, b"cred-ed25519-0123456789");
    let r = signin_at(&mut a, 0, 1000 + crate::challenge::DEFAULT_TTL_MS + 1).result;
    assert_eq!(r.err(), Some(Error::ChallengeExpired));
}

#[test]
fn each_broken_thing_is_refused() {
    for mut a in both() {
        a.origin_override = Some("https://portal.example.test:8443".into());
        assert_eq!(signin(&mut a, 0).err(), Some(Error::WrongOrigin));
        a.origin_override = None;

        a.rp_id_override = Some("example.test".into());
        assert_eq!(signin(&mut a, 0).err(), Some(Error::RpIdHash));
        a.rp_id_override = None;

        a.type_override = Some("webauthn.create".into());
        assert_eq!(signin(&mut a, 0).err(), Some(Error::WrongType));
        a.type_override = None;

        a.cross_origin = true;
        assert_eq!(signin(&mut a, 0).err(), Some(Error::CrossOrigin));
        a.cross_origin = false;

        a.uv = false;
        assert_eq!(signin(&mut a, 0).err(), Some(Error::UserNotVerified));
        a.uv = true;

        a.up = false;
        assert_eq!(signin(&mut a, 0).err(), Some(Error::UserNotPresent));
        a.up = true;

        a.backed_up = true;
        assert_eq!(signin(&mut a, 0).err(), Some(Error::BadBackupFlags));
        a.backup_eligible = true;
        assert!(signin(&mut a, 0).is_ok(), "backed up and eligible is fine");
        a.backed_up = false;
        a.backup_eligible = false;

        a.sign_with_other_key = true;
        assert_eq!(signin(&mut a, 0).err(), Some(Error::BadSignature));
        a.sign_with_other_key = false;
    }
}

#[test]
fn signature_covers_client_data() {
    let mut a = Authenticator::es256(b"cred-es256-0123456789");
    let mut book = ChallengeBook::default();
    let (id, ch) = begin(&mut book, Purpose::SignIn, "", 7);
    let key = a.public_key();
    let mut x = a.assert(&rp(), &ch);
    x.client_data_json.push(b' '); // still valid JSON, different bytes
    let r = verify_assertion(
        &rp(),
        &mut book,
        2000,
        &AssertionInput {
            challenge_id: &id,
            purpose: Purpose::SignIn,
            binding: "",
            credential_id: &x.credential_id,
            authenticator_data: &x.authenticator_data,
            client_data_json: &x.client_data_json,
            signature: &x.signature,
        },
        &StoredCredential {
            credential_id: &x.credential_id,
            public_key: &key,
            counter: 0,
        },
    );
    assert_eq!(r.err(), Some(Error::BadSignature));
}

#[test]
fn an_assertion_for_another_credential_id_is_refused() {
    let mut a = Authenticator::ed25519(1, b"cred-ed25519-0123456789");
    let mut book = ChallengeBook::default();
    let (id, ch) = begin(&mut book, Purpose::SignIn, "", 7);
    let key = a.public_key();
    let x = a.assert(&rp(), &ch);
    let r = verify_assertion(
        &rp(),
        &mut book,
        2000,
        &AssertionInput {
            challenge_id: &id,
            purpose: Purpose::SignIn,
            binding: "",
            credential_id: &x.credential_id,
            authenticator_data: &x.authenticator_data,
            client_data_json: &x.client_data_json,
            signature: &x.signature,
        },
        &StoredCredential {
            credential_id: b"some-other-credential",
            public_key: &key,
            counter: 0,
        },
    );
    assert_eq!(r.err(), Some(Error::WrongCredential));
}

#[test]
fn counter_rules() {
    let mut a = Authenticator::ed25519(1, b"cred-ed25519-0123456789");
    a.counter = 4; // next assertion reports 5
    assert!(signin(&mut a, 4).is_ok());
    a.counter = 4;
    assert_eq!(
        signin(&mut a, 5).err(),
        Some(Error::CounterRegressed),
        "equal"
    );
    a.counter = 1;
    assert_eq!(
        signin(&mut a, 5).err(),
        Some(Error::CounterRegressed),
        "lower"
    );

    // synced passkeys report 0 forever
    let mut s = Authenticator::ed25519(2, b"cred-ed25519-0123456789");
    s.counts = false;
    assert_eq!(signin(&mut s, 0).unwrap().new_counter(), 0);
    assert_eq!(signin(&mut s, 0).unwrap().new_counter(), 0);
    // zero after a non-zero value is a decrease
    assert_eq!(signin(&mut s, 3).err(), Some(Error::CounterRegressed));
}

#[test]
fn register_challenge_cannot_sign_in() {
    let mut a = Authenticator::ed25519(1, b"cred-ed25519-0123456789");
    let mut book = ChallengeBook::default();
    let (id, ch) = begin(&mut book, Purpose::Register, "", 7);
    let key = a.public_key();
    let x = a.assert(&rp(), &ch);
    let r = verify_assertion(
        &rp(),
        &mut book,
        2000,
        &AssertionInput {
            challenge_id: &id,
            purpose: Purpose::Register,
            binding: "",
            credential_id: &x.credential_id,
            authenticator_data: &x.authenticator_data,
            client_data_json: &x.client_data_json,
            signature: &x.signature,
        },
        &StoredCredential {
            credential_id: &x.credential_id,
            public_key: &key,
            counter: 0,
        },
    );
    assert_eq!(r.err(), Some(Error::ChallengeWrongPurpose));
}

fn assertion_fixture(a: &mut Authenticator, stored_counter: u32, expect: &str) -> Fixture {
    let ch = [0x42u8; 32];
    let key = a.public_key();
    let x = a.assert(&rp(), &ch);
    Fixture {
        format: fixture::FORMAT,
        name: "synthetic assertion".into(),
        device: "synthetic".into(),
        rp_id: RP_ID.into(),
        origin: ORIGIN.into(),
        kind: "assertion".into(),
        challenge: b64::encode(&ch),
        binding: String::new(),
        now_ms: 5,
        client_data_json: b64::encode(&x.client_data_json),
        attestation_object: None,
        credential_id: Some(b64::encode(&x.credential_id)),
        authenticator_data: Some(b64::encode(&x.authenticator_data)),
        signature: Some(b64::encode(&x.signature)),
        public_key: Some(StoredKey {
            alg: key.alg_name().into(),
            key: b64::encode(key.key_bytes()),
        }),
        stored_counter,
        expect: expect.into(),
    }
}

#[test]
fn fixtures_round_trip_and_replay() {
    for mut a in both() {
        let f = assertion_fixture(&mut a, 0, "ok");
        let again = Fixture::from_json(&f.to_json()).unwrap();
        assert_eq!(again, f);
        fixture::replay(&again).unwrap();
        // the same answer against a higher stored counter must be refused
        let mut g = f.clone();
        g.stored_counter = 9;
        g.expect = "counter_regressed".into();
        fixture::replay(&g).unwrap();
        // and a wrong expectation is reported
        g.expect = "ok".into();
        assert!(fixture::replay(&g).is_err());
    }
    let a = Authenticator::es256(b"cred-es256-0123456789");
    let ch = [0x43u8; 32];
    let r = a.register(&rp(), &ch, Fmt::SelfPacked);
    let f = Fixture {
        format: fixture::FORMAT,
        name: "synthetic registration".into(),
        device: "synthetic".into(),
        rp_id: RP_ID.into(),
        origin: ORIGIN.into(),
        kind: "registration".into(),
        challenge: b64::encode(&ch),
        binding: "link".into(),
        now_ms: 0,
        client_data_json: b64::encode(&r.client_data_json),
        attestation_object: Some(b64::encode(&r.attestation_object)),
        credential_id: None,
        authenticator_data: None,
        signature: None,
        public_key: None,
        stored_counter: 0,
        expect: "ok".into(),
    };
    fixture::replay(&f).unwrap();
}

#[test]
fn bad_fixtures_are_reported_not_trusted() {
    assert!(Fixture::from_json("{}").is_err());
    assert!(Fixture::from_json("not json").is_err());
    let mut a = Authenticator::ed25519(1, b"cred-ed25519-0123456789");
    let mut f = assertion_fixture(&mut a, 0, "ok");
    f.format = 2;
    assert!(Fixture::from_json(&f.to_json()).is_err());
    f.format = 1;
    f.kind = "other".into();
    assert!(fixture::outcome(&f).is_err());
}

#[test]
fn replays_recorded_fixtures() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let all = fixture::load_dir(&dir).unwrap();
    assert!(all.len() >= 4, "the committed fixtures are there");
    for f in all {
        fixture::replay(&f).unwrap();
    }
}

#[test]
fn stateless_sign_in_challenge_burns_only_on_a_valid_answer() {
    use crate::challenge::StatelessChallenges;
    let mut c = StatelessChallenges::new(&[3; 32], 60_000);
    let mut a = Authenticator::ed25519(1, b"cred-ed25519-0123456789");
    let key = a.public_key();
    let i = c.issue(&[9; 16], Purpose::SignIn, "", 1000);
    let ch = b64::decode(&i.challenge_b64).unwrap();
    let good = a.assert(&rp(), &ch);
    let mut bad = a.assert(&rp(), &ch);
    bad.signature[0] ^= 1;
    let go = |c: &mut StatelessChallenges, x: &crate::synth::Assertion, stored: u32| {
        verify_assertion(
            &rp(),
            c,
            2000,
            &AssertionInput {
                challenge_id: &i.id,
                purpose: Purpose::SignIn,
                binding: "",
                credential_id: &x.credential_id,
                authenticator_data: &x.authenticator_data,
                client_data_json: &x.client_data_json,
                signature: &x.signature,
            },
            &StoredCredential {
                credential_id: &x.credential_id,
                public_key: &key,
                counter: stored,
            },
        )
        .map(|_| ())
    };
    // a forged answer does not use the challenge up...
    assert_eq!(go(&mut c, &bad, 0), Err(Error::BadSignature));
    assert_eq!(c.used_len(), 0);
    // ...the real one still works, once (the second try is refused as used,
    // before the counter is even looked at)
    assert_eq!(go(&mut c, &good, 0), Ok(()));
    assert_eq!(go(&mut c, &good, 0), Err(Error::ChallengeUnknown));
    assert_eq!(c.used_len(), 1);
}
