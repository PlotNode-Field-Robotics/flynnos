//! `privacy-hash LIST [LIST...]`: turn the private list into the secret.
//!
//! Reads the files (one entry per line), picks a random salt, and prints the
//! blob for the GitHub secret `PRIVACY_HASHES` on stdout. Nothing else goes to
//! stdout. Warnings go to stderr and name only line numbers. The entries are
//! never printed or written anywhere.
//!
//! Exit 0 on success, 2 on bad usage or an unreadable file.

#![forbid(unsafe_code)]

use privacy_hash::{Blob, Warning};
use std::fs::File;
use std::io::Read;
use std::process::ExitCode;

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("privacy-hash: {msg}");
            ExitCode::from(2)
        }
    }
}

fn run(args: Vec<String>) -> Result<(), String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Err("usage: privacy-hash LIST_FILE [LIST_FILE...] > blob\n  one entry per line; prints the PRIVACY_HASHES secret value on stdout".into());
    }
    let mut list = String::new();
    for path in &args {
        let mut f = File::open(path).map_err(|e| format!("cannot open {path}: {e}"))?;
        let mut text = String::new();
        f.read_to_string(&mut text)
            .map_err(|e| format!("cannot read {path} as text: {e}"))?;
        list.push_str(&text);
        if !text.ends_with('\n') {
            list.push('\n');
        }
    }
    let mut salt = [0u8; 32];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut salt))
        .map_err(|e| format!("cannot read random bytes from /dev/urandom: {e}"))?;
    let (blob, warnings) = Blob::build(&salt, &list);
    for w in warnings {
        match w {
            Warning::Empty { line } => eprintln!("line {line}: no letters or digits, skipped"),
            Warning::TooLong { line } => eprintln!("line {line}: more than 16 words, skipped"),
            Warning::ShortWord { line } => {
                eprintln!("line {line}: one short word (under 4 characters) will match widely")
            }
        }
    }
    if blob.is_empty() {
        return Err("the list has no usable entries".into());
    }
    println!("{}", blob.encode()?);
    eprintln!("hashed {} entries", blob.len());
    Ok(())
}
