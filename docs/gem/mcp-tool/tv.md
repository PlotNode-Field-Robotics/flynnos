---
id: tv
kind: mcp-tool
summary: Show text, an item, a web page or a YouTube video on one of Flynn's TVs
spec_hash: 2fdc13b24b4aabe2
---
# tv

Writes: yes

Shows something on one of Flynn's TVs from any chat: a screen with the FlynnOS TV app, on the device list with `reach` `screen`. It also puts a new TV on the list.

FlynnOS sends from ARCADE. It talks to the TV over TLS and trusts only the certificate that the screen's record names (`screen_pin`). It sends the key that was set when the TV was paired, which never leaves ARCADE. When the TV does not answer, Home Assistant (the screen's `ha_entity`) wakes it and FlynnOS tries once more. Every show is recorded first, with `why`: what kind of thing it was, and for a page the host it came from. The text itself and the whole address are not kept.

## What it needs

- `do` (required):
  - `show`: show one of `text`, `item`, `url` or `youtube`. Needs `why`.
  - `home`: back to the TV's home screen. Needs `why`.
  - `rest`: the page (`url`) the TV shows as its screensaver, with the same `width`, `bare` and `fit`. Needs `why`.
  - `status`: whether the TV answers, and what it shows.
  - `list`: the ready screens, and those waiting for Flynn.
  - `pair`: puts a new TV on the list as waiting. Needs `name`, `entity` and `address`.
- `screen`: which TV, by name or id (`DV-12`). Left out: the only ready one.
- `text`: plain text, up to 1 MB.
- `item`: an item id (`FT-12`). The TV shows its id, title and body.
- `url`: a whole `http` or `https` address, up to 8 KB. Never put a key or a password in it: the TV keeps it in its own history.
- `youtube`: a YouTube link. The TV plays it in its YouTube app.
- `width`: lays the page out this many CSS pixels wide (320 to 3840). Home Assistant pages need 1920 for their wide layout.
- `bare`: hides Home Assistant's sidebar and its top bar with the view tabs. Home Assistant's own settings are not changed.
- `fit`: scales the page down until it fits the screen's height, on black.
- `why`: why it is shown, up to 200 characters. It is recorded.
- `name`: for `pair`, what Flynn calls the TV, up to 120 characters.
- `entity`: for `pair`, its Home Assistant media player, like `media_player.fire_tv_living_room`. Home Assistant's Android TV integration must reach it over ADB.
- `address`: for `pair`, its host name or IP address on the home network.

Pairing opens the TV app's pairing window over ADB with a one-time code, reads its certificate's SHA-256 from the TV's log, and hands it a new key over TLS. The key never passes through ADB or Home Assistant. Then the TV waits on the list until Flynn approves it on the Portal's Devices page; until then nothing is shown on it.

## What comes back

For `show`, `home` and `rest`: `screen`, `name`, `record` (the number of the recorded show), and from the TV `drawn_ms` (when it was on the screen) and `total_ms`. For a page: `css_width`, the width it was laid out at. `woke` says when Home Assistant had to wake it first.

For `status`: `front` (the app is in front), `resting` (its screensaver runs) and `api` (the TV's Android version). For `pair`: `paired`, `state` `waiting`, `screen_pin` and what comes next.

## When it fails

- `not_found`: no ready screen is called that, or there are several and `screen` was left out. The error lists the ready and the waiting ones.
- `invalid_argument`: more than one of `text`, `item`, `url` and `youtube`; an address that is not whole; a `width` out of range; no `why`.
- `unavailable`: the TV did not answer even after Home Assistant woke it (it may be off at the wall), the certificate at that address is not the one on the list (pair it again, or look who answers there), or ARCADE holds no key for it (pair it again). After "stopped answering" it may have been shown: look before sending it again.
- `not_permitted`: this connection lacks the `devices:write` scope.

## Example

```
{"do":"show","screen":"living room","item":"FT-12","why":"Flynn asked to see it on the TV"}
{"do":"show","url":"http://homeassistant.local:8123/flynnos-home/power","width":1920,"bare":true,"fit":true,"why":"the power page"}
{"do":"pair","name":"bedroom tv","entity":"media_player.fire_tv_bedroom","address":"192.0.2.44"}
```

## See also

- [device](../item-kind/device.md): a screen on the device list, and who makes it ready
- [device](../mcp-tool/device.md): the device list
- [home_assistant](../mcp-tool/home_assistant.md): what wakes a TV
