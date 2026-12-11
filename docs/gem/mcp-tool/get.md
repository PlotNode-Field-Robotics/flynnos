---
id: get
kind: mcp-tool
summary: Get items by id (several at once)
spec_hash: 19f3af6bd024a7a9
---

# get

Reads items, registries and device state by id, several at once.

```
get {"ids": ["T-12", "@devices", "@view/sha256:<hex>/page/2"]}
```

New in this change: `@view/sha256:<hex>` reads a stored file through the shared viewer: what it is, its text, and its pages (`/page/N`, `/text`); see [`@view`](gem://registry/view). `@devices` and `@device/<id>` (with `/ops` and `/ops/<op>`) read the device hub; they need the `devices:read` scope and never contact a device.

`views` are `summary` (the default), `work`, `full` and `history`; `@system` full adds sparklines.

A name in `fields` that no item kind has is ignored, and the answer carries a `warnings` line naming the closest real field (`title` gets "did you mean subject?"), so a typo is not mistaken for an empty field.

Links (FT-361): an item's `links` are the links it starts and `linked_from` the ones that end at it. A link is its own record (`LK-n`) and never changes either end's version, so it is not in `touched` for any type. `relates` is symmetric: it is stored once with the lower id first, so it shows under `links` on the lower item and under `linked_from` on the other, and the row says `symmetric: true`. Read it from either side.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions. `get {"ids":["@orientation"]}` shows the orientation counters (orient-first rate, gate refusals, retraction acknowledgement time, open-loop age, mechanical checkpoint share, exam score) with their windows; see [`@orientation`](gem://registry/orientation).

`get {"ids":["@card"]}` returns the signed orientation card for your session (`card`), the current key's `kid` and `pubkey`, and `prev`, the public halves of replaced keys (empty when the server was not given any). With no good `session` the card has no session. The same document is served by `resources/read flynn://orientation/card` (optionally `?session=<handle>`).

Portal links (FT-284): when the owner has configured the Portal origin (`[sextant].portal_origin`), each item `get` returns carries `url`, its permanent address `<origin>/i/<ID>`. It is built from the id alone, never carries a token or session, and is absent when no valid origin is set. Give it in a reply when you name the record.

Every result of every tool ends with a separate last text block, the drift footer, for example `DISC:1254 · session:1250 · retractions:0 · safe:yes` (head marker, your session's cursor or `none`, open retractions, health). It grows only when relevant (`drift:`, `ack:`, `gate:`, `call brief`) and is at most 160 characters; humans and read-only callers, who never get sessions, are not told `call brief`; `structured_content` is unchanged.

"Show me" (FT-283): `get {"ids":["FT-21"],"show":true}` also puts that item's Portal page on Flynn's open Portal screen, so you can say "look at this" and he is already looking at it. It takes exactly one item id (a list or an `@registry` is refused as `invalid_argument`) and no path: the page is always `/i/<id>`, checked against the Portal's own look-only allowlist (never an approval, security, sign-in or capture page, a sheet, or any other path) before one line is appended to `<data>/show/requests.jsonl`. The service and the browser check again. The answer is the read as usual plus `show`: `{"sent":true,"path":"/i/FT-21"}`, or `{"sent":false,"note":"..."}` when nothing was sent, which is not an error: with `[portal] show = false` ([`flynnosd.portal.show`](gem://config-key/flynnosd.portal.show)), with no Portal reading requests on this box, when the drop file is not private to the service's user, or when this process has shown too often (at least 5 seconds apart, 20 an hour; the service adds its own limits). A show moves no data and is not written to the ledger. A narrow door (`--allow-tools`) that does not list `get` cannot use it; one that does can.

Detail kept off the tool description to fit the token budget: `@system` shows this machine's CPU, memory, disk, power and links (view `full` adds sparklines); an item in view `work` shows its links, blockers, children, claim and last comment; `{"ids":["FT-1","FT-2","FT-3"],"view":"work"}` reads several at once.
