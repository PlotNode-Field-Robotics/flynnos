//! The FlynnOS platform layer: everything that differs between macOS and Linux.
//!
//! Nothing outside this crate should ask "which OS am I on". The pieces:
//!
//! - [`paths`]: where the data, config and log directories live on each OS,
//!   with an override for each (flag/env), as pure functions that tests can
//!   drive with a fake environment.
//! - [`service`]: install, uninstall and status of the background service:
//!   a launchd user agent on macOS, a hardened systemd system unit on Linux.
//!   The unit/plist text is produced by pure functions and pinned by golden files.
//! - [`home_zone`]: the configurable home time zone ([`HomeZone`]), default
//!   `America/Phoenix`, used to show times to people while stored instants stay UTC.
//! - [`lock`]: the single-instance lock on a data directory.
//! - [`signals`]: SIGTERM/SIGINT turned into a polled shutdown flag, plus the
//!   systemd readiness notification.
//!
//! Moving from the Mac to ARCADE is "copy the data dir, start the service":
//! the data dir holds everything that matters and nothing machine specific
//! (the config file lives outside it, in the config dir).

// One audited exception: `lock::sigterm` (kill(2)); everything else is safe.
#![deny(unsafe_code)]

pub mod home_zone;
pub mod lock;
pub mod paths;
pub mod service;
pub mod signals;

pub use home_zone::{HomeZone, ZoneError};
pub use lock::{DataLock, LockError};
pub use paths::{Dirs, Env, Os, Overrides, PathError};
pub use service::{ServiceError, ServiceSpec, ServiceState};
pub use signals::Shutdown;
