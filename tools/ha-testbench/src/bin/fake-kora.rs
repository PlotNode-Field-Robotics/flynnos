//! Kora for the Tentacle app testbench (FT-821 H4): the real `kora` ingest
//! behind TLS, with Flynn's one accept done by the fake.
//! usage: fake-kora --listen ADDR --cert PEM --key PEM --dir DIR --device DV-n
//!                  --log FILE --pub-out FILE

use std::path::PathBuf;

use ha_testbench::kora_tls::Opts;

fn main() {
    let mut o = Opts {
        listen: String::new(),
        cert: PathBuf::new(),
        key: PathBuf::new(),
        dir: PathBuf::new(),
        device: String::new(),
        log: PathBuf::from("fake-kora.jsonl"),
        pub_out: PathBuf::from("kora.pub"),
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let v = it.next().unwrap_or_default();
        match a.as_str() {
            "--listen" => o.listen = v,
            "--cert" => o.cert = v.into(),
            "--key" => o.key = v.into(),
            "--dir" => o.dir = v.into(),
            "--device" => o.device = v,
            "--log" => o.log = v.into(),
            "--pub-out" => o.pub_out = v.into(),
            _ => {
                eprintln!(
                    "usage: fake-kora --listen ADDR --cert PEM --key PEM --dir DIR --device DV-n --log FILE --pub-out FILE"
                );
                std::process::exit(2);
            }
        }
    }
    if o.listen.is_empty() || o.device.is_empty() || o.dir.as_os_str().is_empty() {
        eprintln!("fake-kora: --listen, --device and --dir are required");
        std::process::exit(2);
    }
    if let Err(e) = ha_testbench::kora_tls::run(o) {
        eprintln!("fake-kora: {e}");
        std::process::exit(1);
    }
}
