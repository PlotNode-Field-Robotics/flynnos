//! Fake Home Assistant Supervisor for the Tentacle app (FT-821 H4): answers
//! like the real one does for `hassio_role: default`, logs every request.
//! usage: fake-supervisor --listen ADDR --options FILE --log FILE
//! FILE for --options is the app's options JSON (what bashio::config reads).
//! The app's token comes from $TB_SUPERVISOR_TOKEN (not argv, so it is not
//! in the process list) and is never printed or logged.

fn main() {
    let (mut listen, mut log, mut options) = (
        String::new(),
        "fake-supervisor.jsonl".to_string(),
        String::new(),
    );
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--listen" => listen = it.next().unwrap_or_default(),
            "--log" => log = it.next().unwrap_or(log),
            "--options" => options = it.next().unwrap_or_default(),
            _ => {
                eprintln!("usage: fake-supervisor --listen ADDR --options FILE --log FILE");
                std::process::exit(2);
            }
        }
    }
    let token = std::env::var("TB_SUPERVISOR_TOKEN").unwrap_or_default();
    if listen.is_empty() || token.trim().is_empty() {
        eprintln!("fake-supervisor: --listen and $TB_SUPERVISOR_TOKEN are required");
        std::process::exit(2);
    }
    let options = match std::fs::read_to_string(&options) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("fake-supervisor: --options {options}: {e}");
            std::process::exit(2);
        }
    };
    let l = match std::net::TcpListener::bind(&listen) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("fake-supervisor: bind {listen}: {e}");
            std::process::exit(1);
        }
    };
    println!(
        "ready {}",
        l.local_addr().map(|a| a.to_string()).unwrap_or_default()
    );
    if let Err(e) = ha_testbench::supervisor::serve(l, token, options, &log) {
        eprintln!("fake-supervisor: {e}");
        std::process::exit(1);
    }
}
