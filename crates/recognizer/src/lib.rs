//! RECOGNIZER, the FlynnOS system monitor (issue #88, M-1).
//!
//! What the System panel of the main view shows: CPU, memory, disk, SoC
//! temperature, Raspberry Pi power flags (now and since boot), uptime, OS,
//! network links, failed systemd units, clock sync and the service's own task
//! and memory limits.
//!
//! The crate is split so almost all of it is pure and tested without a
//! machine:
//!
//! - [`model`]: the values a collector returns, and [`model::Snapshot`].
//! - [`ring`]: a fixed-size history ring for sparklines.
//! - [`throttle`]: decoding `vcgencmd get_throttled`.
//! - [`schedule`]: the staggered polling schedule on an injected clock.
//! - [`parse`]: pure parsers for `/proc`, `/sys`, `os-release`, `systemctl`
//!   and the macOS `sysctl` / `vm_stat` output.
//! - [`source`]: the [`source::Source`] trait the collector reads through, and
//!   the injectable [`source::Runner`] for the few commands it runs.
//! - [`linux`], [`macos`], [`fake`]: the sources. [`fake::FakeSource`] is the
//!   virtual ARCADE twin used by tests and CI.
//! - [`limits`]: the service's own cgroup use against its limits.
//! - [`alloc`]: has glibc's allocator give freed memory back.
//! - [`memory`]: this process's own memory and its allocator's.
//! - [`redact`]: interface and unit names reduced to what may leave the box.
//! - [`collector`]: ties a source to a schedule and keeps the latest values
//!   and their histories; [`collector::SystemStatus`] is the thread-safe
//!   handle GRID (gridd, currently flynnosd) and the MCP server share.
//!
//! Read-only telemetry: nothing here writes anywhere, so nothing goes through
//! TRON.

#![deny(unsafe_code)]

pub mod alloc;
pub mod collector;
pub mod fake;
pub mod limits;
pub mod linux;
pub mod macos;
pub mod memory;
pub mod model;
pub mod parse;
pub mod redact;
pub mod ring;
pub mod schedule;
pub mod source;
pub mod throttle;

/// The component's name as shown in output and logs (the crate is
/// `recognizer`). The one place the name is spelled in code.
pub const COMPONENT: &str = "recognizer";

pub use collector::{Collector, SystemStatus};
pub use fake::FakeSource;
pub use model::Metric;
pub use source::{Runner, Source};
