---
id: upload
kind: mcp-tool
summary: Upload files (store attachments)
spec_hash: d4e19540538ee4b9
---

# upload

Writes: yes

Stores files as blobs. Each file comes back as a blob id (`blob:sha256:<hex>`) with its size and type. Uploading does not attach: attach afterwards with the `attach` op.

## What it needs

- `files` (required): 1 to 20 objects. Each is one of:
  - `{"path": "/abs/file"}`: an absolute path under one of the server's upload roots. The file name is taken from the path, so `filename` is not allowed with it. A remote connection cannot use paths. Over SSH, an app whose `flynnos-bridge` runs with `--upload-root DIR` can still send `{"path": ...}` for a file under DIR on its own machine: the bridge reads the file and sends it as base64 itself, so the bytes never pass through the model (at most 1 MiB, the inline limit). See [flynnos bridge](../command/flynnos_bridge.md).
  - `{"base64": "...", "filename": "pic.png"}`: the bytes inline, at most 1 MiB, with a name of 1 to 255 characters. The name is one plain name, not a path. An empty file (0 bytes) is refused.
- `idempotency_key` (required): 8 to 128 characters, see [apply](../mcp-tool/apply.md).
- `session`: your session handle, see [brief](../mcp-tool/brief.md). `upload` is not gated.

## What comes back

`blobs`, one row per file: `blob`, `size`, `mime` (read from the bytes, never from the name), `filename`, `existed` (the same bytes were stored before) and `resource_link` (`flynn://blob/sha256:<hex>`). The same bytes are stored once, however often they are uploaded. Plus the write result and `receipt` as in [apply](../mcp-tool/apply.md).

A client reads the bytes back with MCP `resources/read` on the link: only blobs the ledger recorded, up to 8 MiB, checked against their hash. When the box has the preview service, a preview is made in the background and shows on the attachment row.

## When it fails

Nothing is recorded.

- `not_supported`: the server has no blob store.
- `not_permitted`: a path is outside the upload roots or cannot be uploaded, path uploads are off on this server, or the connection is remote. Send the file as `base64`, or through the bridge's `--upload-root` as above.
- `payload_too_large`: inline over 1 MiB, a file over the per-file limit (512 MiB unless the owner set another) or the store would pass its quota.
- `invalid_argument`: a file that is neither a path nor base64 with a filename, a relative path, bad base64, an empty file, a `filename` that is not one plain name (the message quotes it and suggests its last part), or `filename` with a path.
- `unavailable`: the blob store is busy in another process. Try again.
- `conflict`: the file changed while uploading. Send it again.

## Example

```
upload {"files": [{"path": "/home/me/scans/manual.pdf"}, {"base64": "iVBORw0KGgo=", "filename": "panel.png"}], "idempotency_key": "k-up00001"}
```

Then attach: `plan {"ops": [{"op": "attach", "id": "FT-12", "blob": "blob:sha256:<hex>"}]}` and `apply`. The attachment takes the name the file was uploaded under; send `filename` to name it otherwise.

## See also

- [attach](../plan-op/attach.md): put a stored file on an item
- [view](../registry/view.md): read what a stored file contains
- [apply](../mcp-tool/apply.md): the write result
