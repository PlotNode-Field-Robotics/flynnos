//! Files on the Mac PORTAL runs on, for `a` (attach): path completion like
//! a shell's (one level, `~` for the home folder) and reading one file to
//! upload. Only what Flynn types is read; nothing is listed on its own.

use std::path::PathBuf;

/// The most a file may be: `upload` takes inline files up to 1 MiB.
pub const MAX_FILE: u64 = 1024 * 1024;
/// The most completions offered.
const MAX_MATCHES: usize = 200;

/// `~` and `~/...` made absolute with `$HOME`; a relative path is taken
/// from the home folder too, never from the app's working directory.
pub fn expand(p: &str) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match (p.strip_prefix('~'), home) {
        (Some(rest), Some(mut h)) if rest.is_empty() || rest.starts_with('/') => {
            h.push(rest.trim_start_matches('/'));
            h
        }
        (None, Some(mut h)) if !p.starts_with('/') => {
            h.push(p);
            h
        }
        _ => PathBuf::from(p),
    }
}

/// The names in the folder `partial` points into that start like its last
/// part, in the form typed (`~` kept); folders end in `/`. Hidden names
/// only when the typed part starts with a dot.
pub fn complete(partial: &str) -> Vec<String> {
    let partial = if partial.is_empty() { "~/" } else { partial };
    let partial = if partial == "~" { "~/" } else { partial };
    let (dir, stem) = match partial.rfind('/') {
        Some(i) => (&partial[..=i], &partial[i + 1..]),
        None => ("", partial),
    };
    let base = if dir.is_empty() {
        expand("~")
    } else {
        expand(dir)
    };
    let Ok(rd) = std::fs::read_dir(&base) else {
        return Vec::new();
    };
    let mut out: Vec<String> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.starts_with(stem) || (name.starts_with('.') && !stem.starts_with('.')) {
                return None;
            }
            let is_dir = e.path().is_dir();
            Some(format!("{dir}{name}{}", if is_dir { "/" } else { "" }))
        })
        .take(MAX_MATCHES)
        .collect();
    out.sort();
    out
}

/// The file at `path` (a regular file, at most [`MAX_FILE`]): its name and
/// bytes.
pub fn read_for_upload(path: &str) -> Result<(String, Vec<u8>), String> {
    use std::io::Read;
    let p = expand(path.trim());
    // one open: what is checked is what is read (no swap in between)
    let f = std::fs::File::open(&p).map_err(|e| format!("{path}: {e}"))?;
    let meta = f.metadata().map_err(|e| format!("{path}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{path} is not a file"));
    }
    if meta.len() > MAX_FILE {
        return Err(format!(
            "{path} is {:.1} MiB; PORTAL sends files up to 1 MiB for now",
            meta.len() as f64 / 1_048_576.0
        ));
    }
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| format!("{path} has no file name"))?;
    let mut bytes = Vec::new();
    f.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{path}: {e}"))?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(format!("{path} grew past 1 MiB while it was read"));
    }
    Ok((name, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "portal-attach-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("manuals")).unwrap();
        std::fs::write(d.join("manuals/inverter.pdf"), b"%PDF-1.4").unwrap();
        std::fs::write(d.join("manuals/inverter.png"), b"x").unwrap();
        std::fs::write(d.join(".hidden"), b"x").unwrap();
        std::fs::write(d.join("big.bin"), vec![0u8; MAX_FILE as usize + 1]).unwrap();
        d
    }

    #[test]
    fn completion_is_one_level_like_a_shell() {
        let d = tmp();
        let root = format!("{}/", d.display());
        assert_eq!(complete(&format!("{root}man")), [format!("{root}manuals/")]);
        assert_eq!(
            complete(&format!("{root}manuals/inv")),
            [
                format!("{root}manuals/inverter.pdf"),
                format!("{root}manuals/inverter.png")
            ]
        );
        // hidden names only when asked for
        assert!(!complete(&root).iter().any(|c| c.contains(".hidden")));
        assert_eq!(complete(&format!("{root}.h")), [format!("{root}.hidden")]);
        assert!(complete(&format!("{root}nope")).is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn only_regular_files_up_to_the_limit_are_read() {
        let d = tmp();
        let (n, b) = read_for_upload(&format!("{}/manuals/inverter.pdf", d.display())).unwrap();
        assert_eq!(
            (n.as_str(), b.as_slice()),
            ("inverter.pdf", b"%PDF-1.4".as_slice())
        );
        assert!(
            read_for_upload(&format!("{}/manuals", d.display()))
                .unwrap_err()
                .contains("not a file")
        );
        assert!(
            read_for_upload(&format!("{}/big.bin", d.display()))
                .unwrap_err()
                .contains("1 MiB")
        );
        assert!(read_for_upload(&format!("{}/missing", d.display())).is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn tilde_is_the_home_folder() {
        if let Some(h) = std::env::var_os("HOME") {
            assert_eq!(expand("~/x"), PathBuf::from(&h).join("x"));
            // relative: from home, not from the working directory
            assert_eq!(
                expand("Documents/a.md"),
                PathBuf::from(&h).join("Documents/a.md")
            );
        }
        assert_eq!(expand("/a/b"), PathBuf::from("/a/b"));
    }
}
