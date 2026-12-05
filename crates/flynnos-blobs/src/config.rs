use crate::archive::ArchiveLimits;

/// Tunables. Every limit is configurable; the defaults suit a 2 GB CM4.
#[derive(Debug, Clone)]
pub struct StoreConfig {
    /// Largest single file accepted.
    pub max_file_bytes: u64,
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
}

impl Default for StoreConfig {
    fn default() -> Self {
        StoreConfig {
            max_file_bytes: 256 * 1024 * 1024,
            max_total_bytes: 32 * 1024 * 1024 * 1024,
            gc_grace_secs: 7 * 24 * 60 * 60,
            archive: ArchiveLimits::default(),
            thumb_max_dim: 256,
            max_image_pixels: 48_000_000,
            max_image_alloc: 256 * 1024 * 1024,
        }
    }
}
