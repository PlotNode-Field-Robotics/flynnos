//! Fake EG4 inverters on pseudo-terminals. Each `--link PATH:PROFILE` makes a
//! pty, symlinks PATH to its slave end and serves the synthetic register map
//! of PROFILE (`a` or `b`) as Modbus RTU slave 1. Every request is appended to
//! the `--log` file (`<profile> R03 200 35`, `<profile> W06 335 600`, ...).
//! Writes to registers outside 300..337 and 406..426 get an exception.

use ha_testbench::pty::Pty;
use ha_testbench::rtu;
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn main() {
    let mut links: Vec<(String, char)> = Vec::new();
    let mut log_path: Option<String> = None;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--link" => {
                let v = it.next().unwrap_or_default();
                let (p, prof) = v.rsplit_once(':').unwrap_or((&v, "a"));
                links.push((p.to_string(), prof.chars().next().unwrap_or('a')));
            }
            "--log" => log_path = it.next(),
            _ => {
                eprintln!("usage: fake-eg4 --link PATH:PROFILE [--link ...] --log FILE");
                std::process::exit(2);
            }
        }
    }
    let log_path = log_path.unwrap_or_else(|| "fake-eg4.log".into());
    let log = Arc::new(Mutex::new(
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .expect("open log"),
    ));
    let mut threads = Vec::new();
    for (link, profile) in links {
        let pty = Pty::open().expect("pty");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&pty.slave_path, &link).expect("symlink");
        eprintln!(
            "fake-eg4: profile {profile} on {link} -> {}",
            pty.slave_path
        );
        let log = Arc::clone(&log);
        threads.push(std::thread::spawn(move || serve(pty, profile, log)));
    }
    println!("ready");
    for t in threads {
        let _ = t.join();
    }
}

fn serve(pty: Pty, profile: char, log: Arc<Mutex<std::fs::File>>) {
    let mut slave = rtu::inverter(profile);
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 256];
    loop {
        match pty.read(&mut chunk, Duration::from_millis(200)) {
            Ok(0) => {
                // a half frame that never finished is dropped
                if !buf.is_empty() {
                    buf.clear();
                }
            }
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) => {
                eprintln!("fake-eg4: {e}");
                return;
            }
        }
        while let Some(len) = rtu::request_len(&buf) {
            if buf.len() < len {
                break;
            }
            let frame: Vec<u8> = buf.drain(..len).collect();
            let (reply, ev) = slave.handle(&frame);
            if let Ok(mut f) = log.lock() {
                let _ = writeln!(f, "{profile} {ev}");
            }
            if let Some(r) = reply {
                let _ = pty.write_all(&r);
            }
        }
    }
}
