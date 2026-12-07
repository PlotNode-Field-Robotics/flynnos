---
id: flynnos-mcp --upload-root
kind: cli
summary: flynnos-mcp flag --upload-root DIR
spec_hash: ad10167206fd2ed3
---

# flynnos-mcp --upload-root

A directory that `upload {"path": ...}` may read local files from. Repeat it for more directories. With none, path uploads are refused (`not_permitted`) and only inline base64 (up to 1 MiB) works.

Examples:

- `flynnos-mcp --data disc.seg --upload-root ~/Downloads` lets an agent upload `~/Downloads/manual.pdf`.
- `--upload-root ~/scans --upload-root ~/photos` allows two places.

Why: a stdio agent can name any path, so the server reads only under roots the owner chose. The path is resolved first (symlinks, `..`), so a link inside a root that points outside it is refused too. With the shared service (`--hub`), the service that starts first uses the first client's roots.
