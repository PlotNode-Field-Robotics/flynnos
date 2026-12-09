//! Writes the synthetic replay fixtures: one registration and one assertion
//! per algorithm, made by the software authenticator (labelled synthetic).
//! Not device recordings; real ones are added by hand from a throwaway
//! passkey.
//!
//! `cargo run -p flynnos-webauthn --features test-util --example record_synthetic -- <dir>`

use flynnos_webauthn::fixture::{FORMAT, Fixture, StoredKey};
use flynnos_webauthn::synth::{Authenticator, Fmt};
use flynnos_webauthn::{RelyingParty, b64};

const RP_ID: &str = "portal.example.test";
const ORIGIN: &str = "https://portal.example.test";

fn base(name: &str, kind: &str, challenge: &[u8; 32], client: &[u8]) -> Fixture {
    Fixture {
        format: FORMAT,
        name: name.into(),
        device: "synthetic (software authenticator, not a real device)".into(),
        rp_id: RP_ID.into(),
        origin: ORIGIN.into(),
        kind: kind.into(),
        challenge: b64::encode(challenge),
        binding: "synthetic-link".into(),
        now_ms: 1_000,
        client_data_json: b64::encode(client),
        attestation_object: None,
        credential_id: None,
        authenticator_data: None,
        signature: None,
        public_key: None,
        stored_counter: 0,
        expect: "ok".into(),
    }
}

fn main() {
    let dir = std::env::args()
        .nth(1)
        .expect("usage: record_synthetic <dir>");
    let rp = RelyingParty::new(RP_ID, ORIGIN).unwrap();
    let devices = [
        ("es256", Authenticator::es256(b"synthetic-es256-credential")),
        (
            "eddsa",
            Authenticator::ed25519(5, b"synthetic-eddsa-credential"),
        ),
    ];
    for (alg, mut a) in devices {
        let reg_ch = [0x11u8; 32];
        let r = a.register(&rp, &reg_ch, Fmt::SelfPacked);
        let mut f = base(
            &format!("synthetic registration ({alg}, self attestation)"),
            "registration",
            &reg_ch,
            &r.client_data_json,
        );
        f.attestation_object = Some(b64::encode(&r.attestation_object));
        write(&dir, &format!("synthetic-registration-{alg}.json"), &f);

        let key = a.public_key();
        let as_ch = [0x22u8; 32];
        let x = a.assert(&rp, &as_ch);
        let mut f = base(
            &format!("synthetic assertion ({alg})"),
            "assertion",
            &as_ch,
            &x.client_data_json,
        );
        f.binding = String::new();
        f.credential_id = Some(b64::encode(&x.credential_id));
        f.authenticator_data = Some(b64::encode(&x.authenticator_data));
        f.signature = Some(b64::encode(&x.signature));
        f.public_key = Some(StoredKey {
            alg: key.alg_name().into(),
            key: b64::encode(key.key_bytes()),
        });
        write(&dir, &format!("synthetic-assertion-{alg}.json"), &f);
    }
}

fn write(dir: &str, name: &str, f: &Fixture) {
    let path = std::path::Path::new(dir).join(name);
    std::fs::write(&path, f.to_json() + "\n").unwrap();
    println!("wrote {}", path.display());
}
