---
id: get
kind: mcp-tool
summary: Get items by id (several at once)
spec_hash: cc94e3b66bb7e858
---

# get

Reads items, registries and device state by id, several at once.

```
get {"ids": ["T-12", "@devices", "@view/sha256:<hex>/page/2"]}
```

New in this change: `@view/sha256:<hex>` reads a stored file through the shared viewer: what it is, its text, and its pages (`/page/N`, `/text`); see [`@view`](gem://registry/view). `@devices` and `@device/<id>` (with `/ops` and `/ops/<op>`) read the device hub; they need the `devices:read` scope and never contact a device.
