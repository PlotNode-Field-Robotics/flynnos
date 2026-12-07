//! The blob store plugin's schema (tickets-spec §6, WP-8a).
//!
//! Blobs are not items: a blob is a ledger record (`BlobRecorded`, written by
//! the `upload` path) named by its hash, `blob:sha256:<hex>`, and attaching
//! one is an `attachment` link from an item to that name. This schema has no
//! kinds; registering it turns on the `blob:` link namespace, so `attach`
//! and `link ... to blob:` are accepted. Without it they are `not_supported`.
//!
//! The bytes themselves live in `flynnos-blobs` (a content-addressed file
//! store); this crate never reads them.

use crate::schema::{KindSpec, LinkType, Schema};

/// The schema of the blob store plugin: no kinds, the `blob:` namespace.
#[derive(Clone, Copy, Debug, Default)]
pub struct BlobSchema;

impl Schema for BlobSchema {
    fn name(&self) -> &str {
        "blobs"
    }
    fn kinds(&self) -> &[KindSpec] {
        &[]
    }
    fn link_types(&self) -> &[LinkType] {
        &[]
    }
    fn summary_fields(&self) -> &[&str] {
        &[]
    }
    fn blobs(&self) -> bool {
        true
    }
    fn describe(&self) -> String {
        "Files: upload stores bytes as blob:sha256:<hex>; attach links one to an item.".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Registry;
    use flynnos_links::Ref;
    use std::sync::Arc;

    #[test]
    fn registering_the_blob_schema_opens_the_blob_namespace() {
        let blob = Ref::parse(&format!("blob:sha256:{}", "a".repeat(64))).unwrap();
        let alone = Registry::new()
            .with(Arc::new(crate::TestSchema::default()))
            .unwrap();
        assert!(alone.namespaces().check(&blob).is_err());
        let with = alone.with(Arc::new(BlobSchema)).unwrap();
        assert_eq!(with.namespaces().check(&blob), Ok(false));
    }
}
