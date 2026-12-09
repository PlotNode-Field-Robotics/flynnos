//! Fake eero cloud API on plain http (test only; eero-reader needs the
//! `testbench` feature and EERO_TESTBENCH_ALLOW_HTTP=1 to talk to it).
//! usage: fake-eero --port N --token T --log FILE

fn main() {
    let (mut port, mut token, mut log) = (0u16, String::new(), "fake-eero.log".to_string());
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--port" => port = it.next().and_then(|p| p.parse().ok()).unwrap_or(0),
            "--token" => token = it.next().unwrap_or_default(),
            "--log" => log = it.next().unwrap_or(log),
            _ => {
                eprintln!("usage: fake-eero --port N --token T --log FILE");
                std::process::exit(2);
            }
        }
    }
    if token.is_empty() {
        eprintln!("fake-eero: --token is required");
        std::process::exit(2);
    }
    let l = std::net::TcpListener::bind(("127.0.0.1", port)).expect("bind");
    println!("ready {}", l.local_addr().map(|a| a.port()).unwrap_or(0));
    ha_testbench::eero::serve(l, token, &log);
}
