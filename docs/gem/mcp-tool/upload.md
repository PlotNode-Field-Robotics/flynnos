---
id: upload
kind: mcp-tool
summary: Upload files (store attachments)
spec_hash: 4be030eebd929727
---

# upload

Store files so they can be attached to tickets and other items. Each file comes back as a blob id (`blob:sha256:<hex>`) with its size and its type, which is read from the bytes, never from the file name. Uploading does not attach: attach with a `plan` op afterwards.

Examples:

- A file the server may read (under an `--upload-root`): `{"files":[{"path":"/home/me/scans/manual.pdf"}],"idempotency_key":"k-up00001"}`
- Inline, at most 1 MiB: `{"files":[{"base64":"iVBORw0...","filename":"panel.png"}],"idempotency_key":"k-up00002"}`
- Then: `plan {"ops":[{"op":"attach","id":"FT-12","blob":"blob:sha256:...","filename":"panel.png"}]}` and `apply`.

What you get back: per file `blob`, `size`, `mime`, `filename`, `existed` (the same bytes were uploaded before) and `resource_link` (`flynn://blob/sha256:<hex>`). On a box with the preview service (ARCADE), each upload also asks for a preview in the background; `get` (view work or full) then shows it on the attachment row as `preview` (`pending` until it is made; view full adds the thumbnail). A client reads the bytes back with MCP `resources/read` on that URI: only blobs this ledger recorded, with the read scope, up to 8 MiB, checked against the hash.

Why: the same bytes are stored once however often they are uploaded, and every stored file has its own id, so any single file can be linked from a ticket, an asset or a knowledge article (F-034). Like `comment`, an upload only adds, so it writes at once with an idempotency key instead of plan then apply. Refusals: a path outside the roots is `not_permitted`; over 1 MiB inline or over 512 MiB per file is `payload_too_large`.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.

Every result of every tool ends with a separate last text block, the drift footer, for example `DISC:1254 · session:1250 · retractions:0 · safe:yes` (head marker, your session's cursor or `none`, open retractions, health). It grows only when relevant (`drift:`, `ack:`, `gate:`, `call brief`) and is at most 160 characters; humans and read-only callers, who never get sessions, are not told `call brief`; `structured_content` is unchanged.

Same bytes are stored once. At most 20 files per call. A local file must be under one of the server's upload roots.

The result carries a write receipt in `data.receipt` (seq range, full record hash, tree size, checkpoint reference); see `apply`.
