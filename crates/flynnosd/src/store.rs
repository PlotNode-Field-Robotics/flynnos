//! Opening the DISC file store in the data dir, with the start-up checks.

use crate::config::Config;
use crate::logging;
use disc_sha256::Sha256Digest;
use disc_store_file::{FileStore, Recovery, StoreError};
use std::fmt;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// The DISC segment file inside the data dir.
pub const STORE_FILE: &str = "disc.seg";
/// The MCP socket's directory beside the store (`flynnos_mcp::hub::run_dir`):
/// runtime state, never archived.
pub const MCP_RUN_DIR: &str = "disc.seg.mcp";
/// The ledger's own lock file (taken by this service and by flynnos-mcp):
/// lock state, never archived.
pub const LEDGER_LOCK: &str = "disc.seg.lock";
/// The remote MCP grant store and owner PIN hash (`flynnos-auth`). Secrets'
/// hashes: never exported, never imported, left out of backups.
pub const AUTH_DIR: &str = "auth";
/// Device secrets, the SSH CA key and the connection sockets
/// (docs/design/devices.md). Never exported, never imported, left out of
/// backups: a secret that leaves ARCADE is rotated, not restored.
pub const SECRETS_DIR: &str = "secrets";

/// The most bytes a torn tail may have for start-up to cut it by itself. One
/// partial batch is the only thing a crash can leave; a bigger "tail" means a
/// damaged length field in the middle of a large store, which must be looked at
/// by a person and never truncated automatically.
pub const MAX_AUTO_TRUNCATE: u64 = 16 * 1024 * 1024;

/// What the store holds, as far as the checks went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summary {
    pub records: u64,
    /// `seq` of the newest record; `None` when empty (or not verified).
    pub head_seq: Option<u64>,
    /// Whether the whole hash chain was replayed.
    pub verified: bool,
}

pub struct Opened {
    pub store: FileStore,
    pub summary: Summary,
}

#[derive(Debug)]
pub enum OpenError {
    Store(StoreError),
    /// The stored history does not verify (chain, format or order).
    Verify(String),
    Io(String),
    /// A torn tail too big to be one interrupted write.
    TailTooLarge {
        bytes: u64,
    },
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenError::Store(e) => write!(f, "cannot open the DISC store: {e}"),
            OpenError::Verify(e) => write!(f, "the DISC history does not verify: {e}"),
            OpenError::Io(e) => write!(f, "{e}"),
            OpenError::TailTooLarge { bytes } => write!(
                f,
                "the store ends in {bytes} unreadable bytes, more than one interrupted write can explain; not truncating automatically (restore from an export, or inspect the file)"
            ),
        }
    }
}

impl std::error::Error for OpenError {}

impl From<StoreError> for OpenError {
    fn from(e: StoreError) -> Self {
        OpenError::Store(e)
    }
}

pub fn store_path(data_dir: &Path) -> PathBuf {
    data_dir.join(STORE_FILE)
}

/// Replay the whole chain of `store`.
fn verify(store: &FileStore) -> Result<Summary, OpenError> {
    let state =
        disc::load(store, &Sha256Digest).map_err(|e| OpenError::Verify(format!("{e:?}")))?;
    Ok(Summary {
        records: state.records().len() as u64,
        head_seq: state.head().map(|h| h.seq),
        verified: true,
    })
}

/// Open (creating if new) the store in `data_dir`.
///
/// A torn last write (a crash mid-append: never acknowledged, so safe to drop)
/// is handled per `cfg.recovery`; with truncation, the cut bytes are first
/// copied to `<data>/recovered/` so nothing is thrown away unseen.
pub fn open(data_dir: &Path, cfg: &Config) -> Result<Opened, OpenError> {
    let path = store_path(data_dir);
    let store = match FileStore::open(&path, cfg.sync, Recovery::Refuse) {
        Err(StoreError::TornTail {
            valid_len,
            file_len,
        }) if cfg.recovery == Recovery::TruncateTornTail => {
            if file_len - valid_len > MAX_AUTO_TRUNCATE {
                return Err(OpenError::TailTooLarge {
                    bytes: file_len - valid_len,
                });
            }
            let saved = save_tail(data_dir, &path, valid_len, file_len)?;
            logging::warn(
                "torn tail at the end of the store; truncating (a copy of the cut bytes was kept)",
                &[
                    ("valid_len", &valid_len.to_string()),
                    ("file_len", &file_len.to_string()),
                    ("copy", &saved.display().to_string()),
                ],
            );
            FileStore::open(&path, cfg.sync, Recovery::TruncateTornTail)?
        }
        other => other?,
    };
    let summary = if cfg.verify_on_start {
        verify(&store)?
    } else {
        use disc::Store;
        Summary {
            records: store.len()?,
            head_seq: None,
            verified: false,
        }
    };
    Ok(Opened { store, summary })
}

fn save_tail(data_dir: &Path, path: &Path, valid: u64, len: u64) -> Result<PathBuf, OpenError> {
    let io = |e: std::io::Error| OpenError::Io(format!("saving the torn tail: {e}"));
    let dir = data_dir.join("recovered");
    flynnos_platform::lock::create_private_dir(&dir).map_err(io)?;
    // Never overwrite an earlier copy: add a counter on a name collision.
    let stamp = logging::now_ms();
    let (out, mut dst) = (0u32..)
        .find_map(|n| {
            let name = if n == 0 {
                format!("disc-tail-{stamp}.bin")
            } else {
                format!("disc-tail-{stamp}-{n}.bin")
            };
            let out = dir.join(name);
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&out)
            {
                Ok(f) => Some(Ok((out, f))),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
                Err(e) => Some(Err(e)),
            }
        })
        .expect("unbounded range")
        .map_err(io)?;
    let mut src = fs::File::open(path).map_err(io)?;
    src.seek(SeekFrom::Start(valid)).map_err(io)?;
    std::io::copy(&mut src.take(len.saturating_sub(valid)), &mut dst).map_err(io)?;
    // The copy must be on disk before the original bytes are cut away.
    dst.sync_all().map_err(io)?;
    fs::File::open(&dir)
        .and_then(|d| d.sync_all())
        .map_err(io)?;
    Ok(out)
}

/// Verify the store in `data_dir` without changing anything: `Ok(None)` when
/// there is no store file, else the replayed summary. A torn tail is an error
/// here (never repaired by a read-only check).
pub fn check(data_dir: &Path) -> Result<Option<Summary>, OpenError> {
    let path = store_path(data_dir);
    if !path.exists() {
        return Ok(None);
    }
    let store = FileStore::open(&path, disc_store_file::SyncPolicy::Manual, Recovery::Refuse)?;
    verify(&store).map(Some)
}

#[cfg(test)]
pub(crate) mod testutil {
    use super::*;
    use disc::{Ctx, Draft, State, append};

    /// Write `n` single-record batches of synthetic data into `data_dir`'s store.
    pub fn fill(data_dir: &Path, n: u32) {
        fs::create_dir_all(data_dir).unwrap();
        let mut store = FileStore::open(
            &store_path(data_dir),
            disc_store_file::SyncPolicy::Always,
            Recovery::Refuse,
        )
        .unwrap();
        let mut state = State::new();
        for i in 1..=n {
            let draft = Draft {
                kind: 1,
                sv: 1,
                stream: 7,
                sver: i,
                label: 1,
                credential: false,
                basis: None,
                payload: format!("synthetic item {i}").into_bytes(),
            };
            let ctx = Ctx {
                t_src: 1_000 + i64::from(i),
                tsrc: 1,
                ceiling: 4,
                rules: [0; 32],
                steps: 1,
                signer: 0,
            };
            let next = append(&state, &[draft], &ctx, &Sha256Digest).unwrap();
            disc::persist(&mut store, &state, &next).unwrap();
            state = next;
        }
    }

    pub fn tmpdir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("flynnosd-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::*;
    use super::*;
    use std::io::Write;

    #[test]
    fn opens_new_and_existing_and_verifies() {
        let dir = tmpdir("store-open");
        let cfg = Config::default();
        let o = open(&dir, &cfg).unwrap();
        assert_eq!(o.summary.records, 0);
        drop(o);
        fill(&dir, 3);
        let o = open(&dir, &cfg).unwrap();
        // One record plus its seal per batch.
        assert_eq!(o.summary.records, 6);
        assert_eq!(o.summary.head_seq, Some(5));
        assert!(o.summary.verified);
        assert_eq!(check(&dir).unwrap(), Some(o.summary));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn torn_tail_is_cut_with_a_copy_or_refused() {
        let dir = tmpdir("store-torn");
        fill(&dir, 2);
        let path = store_path(&dir);
        let good = fs::metadata(&path).unwrap().len();
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(&[0, 0, 0, 1, 0, 0])
            .unwrap();

        let refuse = Config {
            recovery: Recovery::Refuse,
            ..Config::default()
        };
        assert!(matches!(
            open(&dir, &refuse),
            Err(OpenError::Store(StoreError::TornTail { .. }))
        ));
        assert!(matches!(
            check(&dir),
            Err(OpenError::Store(StoreError::TornTail { .. }))
        ));

        let o = open(&dir, &Config::default()).unwrap();
        assert_eq!(o.summary.records, 4);
        drop(o);
        assert_eq!(fs::metadata(&path).unwrap().len(), good);
        let kept: Vec<_> = fs::read_dir(dir.join("recovered")).unwrap().collect();
        assert_eq!(kept.len(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_huge_unreadable_tail_is_never_cut_automatically() {
        let dir = tmpdir("store-huge");
        fill(&dir, 2);
        let path = store_path(&dir);
        let before = fs::read(&path).unwrap();
        let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
        // A frame header claiming 100 MiB, followed by 17 MiB of junk.
        f.write_all(&1u32.to_be_bytes()).unwrap();
        f.write_all(&(100u32 << 20).to_be_bytes()).unwrap();
        f.write_all(&0u32.to_be_bytes()).unwrap();
        f.write_all(&vec![7u8; 17 << 20]).unwrap();
        drop(f);
        let err = open(&dir, &Config::default()).err().unwrap();
        assert!(matches!(err, OpenError::TailTooLarge { .. }), "{err}");
        assert!(fs::read(&path).unwrap().starts_with(&before));
        assert!(!dir.join("recovered").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_damaged_middle_does_not_verify() {
        let dir = tmpdir("store-bad");
        fill(&dir, 3);
        let path = store_path(&dir);
        let mut bytes = fs::read(&path).unwrap();
        bytes[30] ^= 0xff;
        fs::write(&path, bytes).unwrap();
        assert!(open(&dir, &Config::default()).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_store_file_checks_as_none() {
        let dir = tmpdir("store-none");
        assert_eq!(check(&dir).unwrap(), None);
        fs::remove_dir_all(&dir).unwrap();
    }
}
