---
id: get
kind: mcp-tool
summary: Get items by id (several at once)
spec_hash: bf26046c9540886a
---

# get

Reads items, registries and device state by id, several at once.

```
get {"ids": ["T-12", "@devices", "@view/sha256:<hex>/page/2"]}
```

New in this change: `@view/sha256:<hex>` reads a stored file through the shared viewer: what it is, its text, and its pages (`/page/N`, `/text`); see [`@view`](gem://registry/view). `@devices` and `@device/<id>` (with `/ops` and `/ops/<op>`) read the device hub; they need the `devices:read` scope and never contact a device.

A name in `fields` that no item kind has is ignored, and the answer carries a `warnings` line naming the closest real field (`title` gets "did you mean subject?"), so a typo is not mistaken for an empty field.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.
