---
id: flynnosd.portal.show
kind: config-key
summary: flynnosd config key `portal.show`
spec_hash: daa22189185109a0
---

# flynnosd.portal.show

`[portal] show` says whether Claude may put a Portal page on your open tab ("Show me", FT-283): Claude points, your tab turns to that page, and a small pointer appears in the top bar that says "Claude showed you: ..." when you tap it. Bool; default `true`. With `false` the daemon does not read show requests at all and no tab is ever moved.

```toml
[portal]
listen = "127.0.0.1:8791"
show = false   # never move my tabs
```

A show request is one line of JSON appended to `<data>/show/requests.jsonl` (the daemon makes the folder with mode 0700 and the file with 0600 at start, and reads nothing from a file that is a symlink, is owned by another user, or is open to group or others). For example `{"path":"/i/FT-21","label":"Pump A history","t":1767225600000,"agent":"claude"}`. Only `path` is needed; `label` is plain text, cleaned and cut to 80 characters; `t`, `session` and `agent` are only logged, except that a `t` more than a minute away from now drops the line. Lines longer than 1024 bytes and lines that are not a valid show are dropped and counted; reading starts at the end of the file, so lines written while the daemon was down are never shown. At most one show goes out every 2 seconds and 30 an hour.

Only look-only pages can be shown: Home, Search, Assets, GitHub, Views (with its own filters), and an item page like `/i/FT-21`. Never sign-in, enrol, Security, Capture, All screens, an approval page, a sheet, or anything outside the Portal; the browser checks the path again before it moves. In the browser the tab that follows is the one you used last; the pointer shows only while a show is in play and has Stop following (kept on that device; Settings turns it back on); Back returns to where you were; and when you are typing or something is open, the tab stays put and the pointer offers Open instead.

Claude asks for a show through the MCP `get` tool: `get {"ids":["FT-21"],"show":true}` (see [`get`](gem://mcp-tool/get)). While this key is `false` the daemon leaves a marker file `<data>/show/off` and that option is a no-op with a note.

Why: Claude can say "look at this" and you are already looking at it, without copying links, while you stay in charge of the tab: it never lands on a page that can change anything, and you can pause it.
