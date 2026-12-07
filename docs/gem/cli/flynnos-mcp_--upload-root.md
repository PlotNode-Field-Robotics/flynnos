---
id: flynnos-mcp --upload-root
kind: cli
summary: flynnos-mcp flag --upload-root DIR
spec_hash: af22c70261ebe34d
---

# flynnos-mcp --upload-root

A directory that `upload {"path": ...}` may read local files from. Repeat it for more directories. With none, path uploads are refused (`not_permitted`) and only inline base64 (up to 1 MiB) works.

For now it is only accepted on a plain stdio server (no `--data`, `--http` or `--hub`): the shared service cannot yet tie roots to each client, and an HTTP or remote caller must never read this machine's files. Those clients upload base64.

Examples:

- `flynnos-mcp --blobs ~/flynnos-blobs --upload-root ~/Downloads` lets the agent upload `~/Downloads/manual.pdf`.
- `--upload-root ~/scans --upload-root ~/photos` allows two places.

Rules: a root cannot be `/` or overlap the data or blob directory. A path must be absolute, under a root as written, with no `.` or `..`; it is opened without following a final link and without blocking, must be a regular file, and the opened file's real path must still be under a root (so a linked directory out of a root, or a file swapped for a link mid-call, is refused). Anything refused gets the same answer, which does not repeat the path.
