//! Opening the DISC file store in the data dir, with the start-up checks.

use crate::config::Config;
use crate::logging;
use disc_store_file::{FileStore, Recovery, StoreError};
use flynnos_items::store::Loaded;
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
/// Device secrets and the service's own SSH key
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
    /// The store, with its verified state unless `verify_on_start` is off.
    pub store: Loaded<FileStore>,
    pub summary: Summary,
    /// Why the store takes no writes, when it was opened read-only.
    pub read_only: Option<String>,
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
fn verify(store: FileStore) -> Result<(Loaded<FileStore>, Summary), OpenError> {
    let ledger = Loaded::verify(store).map_err(|e| OpenError::Verify(format!("{e:?}")))?;
    let state = ledger.state();
    let summary = Summary {
        records: state.map_or(0, |s| s.records().len() as u64),
        head_seq: state.and_then(|s| s.head()).map(|h| h.seq),
        verified: true,
    };
    Ok((ledger, summary))
}

/// Open (creating if new) the store in `data_dir`.
///
/// A torn last write (a crash mid-append: never acknowledged, so safe to drop)
/// is handled per `cfg.recovery`; with truncation, the cut bytes are first
/// copied to `<data>/recovered/` so nothing is thrown away unseen.
///
/// On a full disk that copy cannot be made. Nothing is cut then: the store is
/// opened read-only over its whole frames, so the service starts and serves
/// reads; a restart once there is space recovers the tail.
pub fn open(data_dir: &Path, cfg: &Config) -> Result<Opened, OpenError> {
    open_with(data_dir, cfg, save_tail)
}

/// [`open`], with the tail copier given (tests stand in a full disk).
fn open_with(
    data_dir: &Path,
    cfg: &Config,
    save: impl FnOnce(&Path, &Path, u64, u64) -> std::io::Result<PathBuf>,
) -> Result<Opened, OpenError> {
    let path = store_path(data_dir);
    let mut read_only = None;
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
            match save(data_dir, &path, valid_len, file_len) {
                Ok(saved) => {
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
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded
                    ) =>
                {
                    let why = "the disk is full, so the torn tail of the store could not be copied aside: started read-only; free disk space, then restart";
                    logging::error(why, &[("error", &e.to_string())]);
                    read_only = Some(why.to_string());
                    FileStore::open_read_only_before_torn_tail(&path)?
                }
                Err(e) => return Err(OpenError::Io(format!("saving the torn tail: {e}"))),
            }
        }
        other => other?,
    };
    let (store, summary) = if cfg.verify_on_start {
        verify(store)?
    } else {
        use disc::Store;
        let summary = Summary {
            records: store.len()?,
            head_seq: None,
            verified: false,
        };
        (Loaded::unverified(store), summary)
    };
    Ok(Opened {
        store,
        summary,
        read_only,
    })
}

fn save_tail(data_dir: &Path, path: &Path, valid: u64, len: u64) -> std::io::Result<PathBuf> {
    let dir = data_dir.join("recovered");
    flynnos_platform::lock::create_private_dir(&dir)?;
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
        .expect("unbounded range")?;
    let copied = fs::File::open(path).and_then(|mut src| {
        src.seek(SeekFrom::Start(valid))?;
        std::io::copy(&mut src.take(len.saturating_sub(valid)), &mut dst)?;
        // The copy must be on disk before the original bytes are cut away.
        dst.sync_all()?;
        fs::File::open(&dir)?.sync_all()
    });
    if let Err(e) = copied {
        // Our own half-made copy; the bytes are all still in the store.
        let _ = fs::remove_file(&out);
        return Err(e);
    }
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
    verify(store).map(|(_, summary)| Some(summary))
}

#[cfg(test)]
pub(crate) mod testutil {
    use super::*;
    use disc::{Ctx, Draft, State, append};
    use disc_sha256::Sha256Digest;

    /// Append the record step 2 of FT-1554 will write; only tests write it
    /// now. `stream` is any stream of its own.
    pub fn forget(data_dir: &Path, hash: &str, stream: u64) {
        let mut store = FileStore::open(
            &store_path(data_dir),
            disc_store_file::SyncPolicy::Always,
            Recovery::Refuse,
        )
        .unwrap();
        let state = disc::load(&store, &Sha256Digest).unwrap();
        let draft = Draft {
            kind: flynnos_items::model::kinds::BLOB_FORGOTTEN,
            sv: 1,
            stream,
            sver: u32::try_from(state.stream_seqs(stream).len()).unwrap() + 1,
            label: 1,
            credential: false,
            basis: None,
            payload: serde_json::to_vec(&serde_json::json!({
                "m": {"rc": 1, "t": 1000, "agent": "owner", "session": "s"},
                "e": "blob_forgotten", "hash": hash,
            }))
            .unwrap(),
        };
        let ctx = Ctx {
            t_src: 5_000,
            tsrc: 1,
            ceiling: 4,
            rules: [0; 32],
            steps: 1,
            signer: 0,
        };
        let next = append(&state, &[draft], &ctx, &Sha256Digest).unwrap();
        disc::persist(&mut store, &state, &next).unwrap();
    }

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

    /// FT-1779: the state verified at start is handed on, so the items store
    /// does not replay the chain again. With the check off there is none.
    #[test]
    fn open_hands_on_the_state_it_verified() {
        let dir = tmpdir("store-handon");
        fill(&dir, 3);
        let o = open(&dir, &Config::default()).unwrap();
        assert_eq!(o.store.state().map(|s| s.len()), Some(6));
        drop(o);
        let off = Config {
            verify_on_start: false,
            ..Config::default()
        };
        let o = open(&dir, &off).unwrap();
        assert!(o.store.state().is_none());
        assert_eq!((o.summary.records, o.summary.verified), (6, false));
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

    /// FT-1506: with no room to copy the torn tail aside the service still
    /// starts, serves what is stored and leaves the file as it is.
    #[test]
    fn a_full_disk_starts_read_only_and_cuts_nothing() {
        use disc::Store;
        use std::io::{Error, ErrorKind};
        let dir = tmpdir("store-full");
        fill(&dir, 2);
        let path = store_path(&dir);
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(&[0, 0, 0, 1, 0, 0])
            .unwrap();
        let before = fs::read(&path).unwrap();

        let full = |_: &Path, _: &Path, _, _| Err(Error::from(ErrorKind::StorageFull));
        let mut o = open_with(&dir, &Config::default(), full).unwrap();
        assert_eq!((o.summary.records, o.summary.head_seq), (4, Some(3)));
        assert!(o.read_only.as_deref().unwrap().contains("disk is full"));
        assert_eq!(
            o.store.store_mut().append_batch(&[b"x".to_vec()]),
            Err(StoreError::Poisoned)
        );
        drop(o);
        assert_eq!(fs::read(&path).unwrap(), before);

        // any other failure still stops the start, as before
        let denied = |_: &Path, _: &Path, _, _| Err(Error::from(ErrorKind::PermissionDenied));
        assert!(matches!(
            open_with(&dir, &Config::default(), denied),
            Err(OpenError::Io(_))
        ));
        // with space again, the usual recovery
        let o = open(&dir, &Config::default()).unwrap();
        assert!(o.read_only.is_none());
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
