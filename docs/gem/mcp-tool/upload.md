---
id: upload
kind: mcp-tool
summary: Upload files (store attachments)
spec_hash: b91807d07fe3a7bb
---

# upload

Writes: yes

Stores files as blobs. Nothing is deleted automatically. Only Flynn can forget a stored file for good (in the Portal, with a passkey); older backups still hold it, and the same bytes are refused if uploaded again. `get @system` shows the store's use against its quota. Each file comes back as a blob id (`blob:sha256:<hex>`) with its size and type. Uploading does not attach: attach afterwards with the `attach` op.

## What it needs

- `files` (required): 1 to 20 objects. Each is one of:
  - `{"text": "...", "filename": "design.md"}`: a UTF-8 document as it is, such as markdown, at most 1 MiB in UTF-8, with a name of 1 to 255 characters. Nothing has to be turned into base64 first, so a design doc costs its own length once. An empty text is refused.
  - `{"path": "/abs/file"}`: a file the server reads itself, so its bytes never pass through the model. Two places qualify:
    - On the service on ARCADE: a file in ARCADE's files folder, `files` in the home folder of ARCADE's login (`/home/claude/files`), which is where [device_copy](../mcp-tool/device_copy.md) puts files. It is read on ARCADE, as root, by a small program sent with the call: only a regular file under that folder, never through a link, never with `.` or `..` in the path, never a file with a second hard link, and at most about 1.9 MB. Nothing else on ARCADE can be read this way. It needs the `devices:shell` permission, the same as `device run`, which could read the file anyway.
    - On a local stdio server: a file under one of its upload roots (`--upload-root DIR`). A local server that also reaches devices sends a path outside its roots on to ARCADE's files folder, as above; there a path outside that folder gets one answer whatever is at it. Over SSH, an app whose `flynnos-bridge` runs with `--upload-root DIR` can still send `{"path": ...}` for a file under DIR on its own machine: the bridge reads the file and sends it as base64 itself, so the bytes never pass through the model (at most 1 MiB, the inline limit). See [flynnos bridge](../command/flynnos_bridge.md).
    The file name is taken from the path unless `filename` is sent too.
  - `{"base64": "...", "filename": "pic.png"}`: other bytes inline, at most 1 MiB, with a name of 1 to 255 characters. The name is one plain name, not a path. An empty file (0 bytes) is refused.
- `idempotency_key` (required): 8 to 128 characters, see [apply](../mcp-tool/apply.md).
- `session`: your session handle, see [brief](../mcp-tool/brief.md). `upload` is not gated. A session with no model on record gets `model_warning` once, see [brief](../mcp-tool/brief.md).

## What comes back

`blobs`, one row per file: `blob`, `size`, `mime` (read from the bytes, never from the name), `filename`, `existed` (the same bytes were stored before) and `resource_link` (`flynn://blob/sha256:<hex>`). The same bytes are stored once, however often they are uploaded. Plus the write result and `receipt` as in [apply](../mcp-tool/apply.md).

A client reads the bytes back with MCP `resources/read` on the link: only blobs the ledger recorded, up to 8 MiB, checked against their hash. When the box has the preview service, a preview is made in the background and shows on the attachment row.

## When it fails

Nothing is recorded.

- `not_supported`: the server has no blob store.
- `not_permitted`: a path is outside ARCADE's files folder or the upload roots, is a link or has one on the way (the files folder itself too), has a second hard link, path uploads are off on this server, or the connection lacks `devices:shell`. A local path under the upload roots that is missing or not a regular file gets this too, with the same words as one outside them. The message names the route that works for this connection: on the service, a path under the files folder, `device_copy` with `store_blob`, or `text`; on a local server without roots, how to set `--upload-root`.
- `not_found`: no such file (or folder on the way) in ARCADE's files folder.
- `payload_too_large`: inline (text or base64) over 1 MiB, a path on ARCADE over about 1.9 MB, a file over the per-file limit (512 MiB unless the owner set another) or the store would pass its quota.
- `invalid_argument`: a path in ARCADE's files folder that is a folder, a FIFO or a device rather than a regular file (pack a folder with tar first), a file that is not exactly one of path, text with a filename or base64 with a filename, a relative path, bad base64, an empty file or text, or a `filename` that is not one plain name (the message quotes it and suggests its last part).
- `illegal_state`: ARCADE itself is not on the device list, so a path there cannot be read.
- `unavailable`: ARCADE did not answer the read, or the blob store is busy in another process. Try again.
- `conflict`: the file changed while uploading. Send it again.

## Example

```
upload {"files": [{"text": "# Design\n\nThe plan.", "filename": "design.md"}], "idempotency_key":"k-<new key>"}
upload {"files": [{"path": "/home/claude/files/DV-7/design-2026-12-15-175213.md", "filename": "design.md"}], "idempotency_key":"k-<new key>"}
upload {"files": [{"base64": "iVBORw0KGgo=", "filename": "panel.png"}], "idempotency_key":"k-<new key>"}
```

Then attach: `plan {"ops": [{"op": "attach", "id": "FT-12", "blob": "blob:sha256:<hex>"}]}` and `apply`. The attachment takes the name the file was uploaded under; send `filename` to name it otherwise.

## See also

- [attach](../plan-op/attach.md): put a stored file on an item
- [device_copy](../mcp-tool/device_copy.md): bring a file from a device and store it in the same call
- [view](../registry/view.md): read what a stored file contains
- [apply](../mcp-tool/apply.md): the write result
