---
id: detach
kind: plan-op
summary: plan/apply op `detach`
spec_hash: fbf1af37de498991
---

# detach

Remove an attachment from an item, by its link id.

Examples:

- `{"op":"detach","link":"LK-41"}` (the `lk` of the row in `get {"ids":["FT-12"],"view":"work"}` under `attachments`)

Rules: only `attachment` links; any other link is refused with a fix that says to use `unlink`. A link already removed is a `conflict`. The file itself stays: when no item has it attached any more, its cleanup clock starts (removed after 30 days unattached, tickets-spec §6). Undo puts the attachment back as a new link.

Why: detach is the safe narrow form of `unlink` for files, so a typo in a link id cannot remove a `blocks` or `parent` link.
