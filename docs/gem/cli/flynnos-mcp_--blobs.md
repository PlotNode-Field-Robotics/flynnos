---
id: flynnos-mcp --blobs
kind: cli
summary: flynnos-mcp flag --blobs DIR
spec_hash: f8c5efe0ab66be3c
---

# flynnos-mcp --blobs

Where `upload` keeps the bytes of uploaded files. Without it the blob store is `blobs/` beside the `--data` ledger; an in-memory server with no `--data` and no `--blobs` has no blob store, and `upload` answers `not_supported`.

Examples:

- `flynnos-mcp --data ~/flynnos/disc.seg` stores blobs in `~/flynnos/blobs/`.
- `flynnos-mcp --data disc.seg --blobs /srv/flynnos/blobs` keeps them on another disk.

Why: the ledger records only each file's hash, size and type; the bytes live in a content-addressed store (one file per hash, written once), so the same file uploaded twice takes space once. With the shared service (`--hub`), the service that starts first uses the first client's `--blobs`.
