//! Fake DELTA Pro for the test bench: `ecoflow-fake [--listen ADDR:PORT]
//! [--interval-ms N] [--record FILE]`. Replays synthetic frames and applies and
//! records control frames. Never used against a real unit.

fn main() {
    let mut listen = "127.0.0.1:8055".to_string();
    let mut interval = 500u64;
    let mut record = None;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--listen" => listen = it.next().unwrap_or_default(),
            "--interval-ms" => interval = it.next().and_then(|v| v.parse().ok()).unwrap_or(500),
            "--record" => record = it.next(),
            _ => {
                eprintln!(
                    "usage: ecoflow-fake [--listen ADDR:PORT] [--interval-ms N] [--record FILE]"
                );
                std::process::exit(2);
            }
        }
    }
    if let Err(e) =
        ecoflow_reader::fake::run(&listen, std::time::Duration::from_millis(interval), record)
    {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
