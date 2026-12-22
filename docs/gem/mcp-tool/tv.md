---
id: tv
kind: mcp-tool
summary: Show text, an item, a web page, a YouTube video, a picture or a PDF page on one of Flynn's TVs
spec_hash: 8fc452995b3575ee
---
# tv

Writes: yes

Shows something on one of Flynn's TVs from any chat: a screen with the FlynnOS TV app, on the device list with `reach` `screen`. It also puts a new TV on the list.

FlynnOS sends from ARCADE. It talks to the TV over TLS and trusts only the certificate that the screen's record names (`screen_pin`). It sends the key that was set when the TV was paired, which never leaves ARCADE: it is kept in claude's own folder there, readable by claude and by anyone with sudo on ARCADE. When the TV does not answer, Home Assistant (the screen's `ha_entity`) wakes it and FlynnOS tries once more. Every show is recorded first, with `why`: what kind of thing it was (for an item its id and size), for a page the host it came from, for a file its size (and a PDF's page). The text, the file and the whole address are not kept, and neither is what the TV says back: only fixed phrases. A show, a wake and a second try included, takes at most about 45 seconds; a picture or a PDF page, which ARCADE draws first, at most about 55.

## What it needs

- `do` (required):
  - `show`: show one of `text`, `item`, `url`, `youtube` or `file`. Needs `why`.
  - `home`: back to the TV's home screen. Needs `why`.
  - `rest`: the page (`url`) the TV shows as its screensaver, with the same `width`, `bare` and `fit`. Needs `why`.
  - `status`: whether the TV answers, and what it shows.
  - `list`: the ready screens, and those waiting for Flynn. Needs only `devices:read`.
  - `pair`: puts a new TV on the list as waiting. Needs `name`, `entity` and `address`. A TV already on the list gets a new key. If its address and player are the ones on the list, its record stays as it is; if they differ, or it was retired, a new waiting record is made for Flynn to approve (a waiting record somebody changed stays as it is, and the answer says to set the new details on it).
- `screen`: which TV, by name or id (`DV-12`). Left out: the only ready one.
- `text`: plain text, up to 1 MB.
- `item`: an item id (`FT-12`). The TV shows its id, title and body.
- `url`: a whole `http` or `https` address, up to 8 KB. Never put a key or a password in it: the TV keeps it in its own history.
- `youtube`: an `https` link on `youtube.com`, `www.youtube.com` or `youtu.be`. The TV plays it in its YouTube app.
- `file`: a stored file, by its blob id (`blob:sha256:...`, which `upload` gives and `get` on an item lists): a picture (JPEG, PNG, GIF, WebP, BMP, HEIC) or a PDF, up to 20 MB. ARCADE turns a phone photo upright and shrinks it to the screen; of an animated GIF or WebP, the screen shows the first frame. A HEIC goes as it is, and the TV decides whether it can read it. The TV cannot draw PDFs, so ARCADE draws the page and sends it as a picture. On ARCADE the picture and the page are drawn as user nobody, with limits on memory (512 MB), time (25 s each) and size (50 million pixels). Reading a file also needs the read scope.
- `page`: for a PDF, the page to show, from 1. Left out: the first.
- `width`: lays the page out this many CSS pixels wide (320 to 3840). Home Assistant pages need 1920 for their wide layout.
- `bare`: hides Home Assistant's sidebar and its top bar with the view tabs. Home Assistant's own settings are not changed.
- `fit`: scales the page down until it fits the screen's height, on black.
- `why`: why it is shown, up to 200 characters. It is recorded.
- `name`: for `pair`, what Flynn calls the TV, up to 120 characters.
- `entity`: for `pair`, its Home Assistant media player, like `media_player.fire_tv_living_room`. Home Assistant's Android TV integration must reach it over ADB.
- `address`: for `pair`, its IP address on the home network: 10.x, 172.16 to 172.31, 192.168.x, or IPv6 `fc00::/7`.

Pairing opens the TV app's pairing window over ADB with a one-time code, reads its certificate's SHA-256 from the TV's log, and hands it a new key over TLS. The key never passes through ADB or Home Assistant. Then the TV waits on the list until Flynn approves it on the Portal's Devices page; until then nothing is shown on it.

## What comes back

For `show`, `home` and `rest`: `screen`, `name`, `record` (the number of the recorded show), and from the TV `drawn_ms` (when it was on the screen) and `total_ms`. For a page: `css_width`, the width it was laid out at. For a PDF: `page` and `pages`, how many it has. `woke` says when Home Assistant had to wake it first.

For `status`: `answers` (it answered), `app_in_front` (the FlynnOS app is in front; false means another app or a dark screen), `resting` (its screensaver runs), `app_api_level` (the TV's Android API level), `last_shown` (what FlynnOS last put there and when) and `say`, one line in plain words. For `list`: `screens` (ready, with id and name) and `waiting`. For `pair`: `paired`, `state` `waiting`, `screen_pin` and what comes next; for a TV already on the list with the same address and player, `again` with its id. When a ready TV moved, `replaces` names its record, which stays as it is until Flynn approves the new one on the Portal as that TV set up again.

## When it fails

- `not_found`: no ready screen is called that, or there are several and `screen` was left out. The error lists the ready and the waiting ones.
- `invalid_argument`: more than one of `text`, `item`, `url`, `youtube` and `file`; an address that is not whole; a YouTube link the TV app would refuse; a `width` out of range; a file that is neither a picture nor a PDF, or over 20 MB; `page` for a picture; no `why`; for `pair`, an address off the home network.
- `not_found` for `file`: no stored file has that id.
- `illegal_state`: the screen has no address on the list (pair it again), or ARCADE itself is not on the list. For `pair` also: it is not certain which device Home Assistant's key is for, see [home_assistant](../mcp-tool/home_assistant.md).
- `unavailable`: ARCADE could not prepare the picture (too big, too slow or broken; then nothing is sent), could not read the PDF or draw that page (it needs poppler-utils; the error says when a PDF has fewer pages), ran out of time before sending, the TV did not answer even after Home Assistant woke it (it may be off at the wall), the certificate at that address is not the one on the list (pair it again, or look who answers there), or ARCADE holds no key for it (pair it again). After "stopped answering" it may have been shown: look before sending it again.
- `not_permitted`: this connection lacks the `devices:write` scope (`devices:read` for `list`).

## Example

```
{"do":"show","screen":"living room","item":"FT-12","why":"Flynn asked to see it on the TV"}
{"do":"show","url":"http://homeassistant.local:8123/flynnos-home/power","width":1920,"bare":true,"fit":true,"why":"the power page"}
{"do":"show","file":"blob:sha256:<64 hex>","page":3,"why":"page 3 of the manual"}
{"do":"pair","name":"bedroom tv","entity":"media_player.fire_tv_bedroom","address":"10.0.0.44"}
```

## See also

- [device](../item-kind/device.md): a screen on the device list, and who makes it ready
- [device](../mcp-tool/device.md): the device list
- [home_assistant](../mcp-tool/home_assistant.md): what wakes a TV
