use crate::archive::ArchiveLimits;

/// Tunables. Every limit is configurable; the defaults suit a 2 GB CM4.
#[derive(Debug, Clone)]
pub struct StoreConfig {
    /// Largest single file accepted.
    pub max_file_bytes: u64,
    /// Largest upload the ingester takes (never more than `max_file_bytes`).
    pub max_upload_bytes: u64,
    /// Total bytes of blobs the store will hold.
    pub max_total_bytes: u64,
    /// How long an unreferenced blob survives before GC removes it.
    pub gc_grace_secs: u64,
    /// Caps for archive listing.
    pub archive: ArchiveLimits,
    /// Longest side of a generated thumbnail.
    pub thumb_max_dim: u32,
    /// Images with more pixels than this are not decoded (width x height).
    pub max_image_pixels: u64,
    /// Decoder allocation cap in bytes.
    pub max_image_alloc: u64,
    /// Previews running at once; the rest wait. Previews are the memory-hungry
    /// part, so keep this at 1 or 2 on a 2 GB box.
    pub max_concurrent_previews: usize,
    /// Clocks before this Unix time are not believed (a CM4 has no RTC and
    /// boots at 1970 until NTP). While the clock is below it GC deletes
    /// nothing, and grace periods count only from the first sweep that sees a
    /// believable clock. Default: mid 2026, the build date of this code.
    pub min_sane_time: u64,
}

impl Default for StoreConfig {
    fn default() -> Self {
        StoreConfig {
            max_file_bytes: 512 * 1024 * 1024,
            max_upload_bytes: 512 * 1024 * 1024,
            max_total_bytes: 32 * 1024 * 1024 * 1024,
            gc_grace_secs: 30 * 24 * 60 * 60,
            archive: ArchiveLimits::default(),
            thumb_max_dim: 256,
            max_image_pixels: 24_000_000,
            max_image_alloc: 128 * 1024 * 1024,
            max_concurrent_previews: 1,
            min_sane_time: 1_780_000_000,
        }
    }
}
