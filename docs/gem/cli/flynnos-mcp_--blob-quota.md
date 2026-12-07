---
id: flynnos-mcp --blob-quota
kind: cli
summary: flynnos-mcp flag --blob-quota BYTES
spec_hash: 43363a0fe7a6e651
---

# flynnos-mcp --blob-quota

The most bytes the blob store may hold. An upload that would pass it is refused with `payload_too_large` and nothing is recorded. Default 8 GiB, sized for a small disk such as ARCADE's.

Examples:

- `flynnos-mcp --data disc.seg --blob-quota 2147483648` caps the store at 2 GiB.
- `flynnos-mcp --data disc.seg --blobs /mnt/big/blobs --blob-quota 107374182400` gives a bigger disk 100 GiB.

Why: files are the one thing that can fill the disk the ledger lives on. With the shared service (`--hub`), the service that starts first uses the first client's quota.
