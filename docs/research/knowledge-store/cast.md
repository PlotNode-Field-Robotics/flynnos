# Showing Knowledge Store items on screens (cast research)

"(unv)" = from general knowledge, not a page I fetched.

## Key insight
Every path wants a URL the target can fetch from ARCADE. So ARCADE: (1) renders the item to a displayable form (PNG/JPEG for images and PDF pages, or self-contained HTML), (2) serves it at a short-lived LAN URL by IP, (3) tells the display to load it. Only step 3 differs per device. PDFs are never sent natively except to a browser; rasterize with pdfium-render or `pdftoppm` (unv).

## Google Cast (Chromecast, Google TV, many TVs)
- Default Media Receiver (DMR): HA docs say play_media takes a MIME type plus an HTTP(S) URL, e.g. `image/jpeg`; DLNA/SMB sources unsupported. Chromecasts don't resolve mDNS and use Google DNS, so URLs must use a raw IP (`.local` fails). Cross-subnet needs mDNS forwarding or known IPs. [HA Cast](https://www.home-assistant.io/integrations/cast/)
- Rust: [`rust_cast`](https://docs.rs/crate/rust_cast/latest/source/README.md) 0.21.0 connects by IP, loads media by URL, stops the current app. Its discovery isn't documented; browse `_googlecast._tcp` with `mdns-sd` (unv). Newer [`cast-sender`](https://docs.rs/crate/cast-sender/0.3.0) not evaluated. Protocol: protobuf over TLS port 8009 with a self-signed cert, so skip verification (LAN only).
- Auth: none for same-LAN senders. Latency ~1-3 s to launch DMR (unv). Replace = new LOAD; stop = stop app.
- Custom receiver (HTML, PDF.js): $5 one-time registration, each test device must be registered (wait ~15 min, power-cycle); HTTPS required once published. [Cast registration](https://developers.google.com/cast/docs/registration) Defer.
- HA's Cast dashboard (`cast.show_lovelace_view`) requires HA over https://, which conflicts with LAN-only. [HA Cast](https://www.home-assistant.io/integrations/cast/)

## AirPlay
No mature Rust sender known. Use HA's Apple TV integration or `pyatv` (unv); pairing is a one-time PIN with stored credentials. Low priority unless an Apple TV exists.

## DLNA/UPnP
- [`upnp-client`](https://docs.rs/crate/upnp-client/latest) 0.1.11 (MIT): discovery, MediaRenderer Load/Play/Pause/Stop. [`rupnp`](https://docs.rs/crate/rupnp/latest) is lower level (SSDP+SOAP).
- Flow: `SetAVTransportURI` with correct DIDL-Lite metadata, then `Play`; `Stop` to clear. No auth, fully local.
- Pitfalls: JPEG/PNG only on most TVs, no PDF; vendor quirks; many modern TVs ship DLNA disabled.

## Roku / Fire TV
- Roku ECP is plain HTTP on port 8060 (unv): launches channels and sends keys but can't show an arbitrary image without a channel that accepts a URL. Awkward.
- Fire TV: ADB over network (one-time on-screen key prompt), `am start -a VIEW -d <url>` (unv), or install a kiosk browser. Best of the two, still low priority.

## Via Home Assistant (HA Yellow)
ARCADE calls `POST /api/services/<domain>/<service>` (reqwest + long-lived token) or WebSocket. Local, no cloud.
- `media_player.play_media` with an image URL works for any HA media_player (Cast, DLNA DMR, Apple TV, Android TV): one code path for many TVs. Stop with `media_stop`.
- `browser_mod` (HACS): `navigate`, `popup` (HTML or card content, sizes up to fullscreen, `autoclose`/`timeout`), `close_popup`, `javascript`, targeted by `browser_id`; server calls without an id hit all registered browsers. [services](https://github.com/thomasloven/hass-browser_mod/blob/e57867a41f2535d985038ae132765fc587fe809f/documentation/services.md) Needs the browser open on HA and registered. The `javascript` service means HA admin = code execution in those browsers.
- Fully Kiosk: `fully_kiosk.load_url`, `set_config`, `start_application`, screen/brightness controls. Needs Remote Admin enabled (paid Fully Plus license), device IP and password. [HA Fully Kiosk](https://www.home-assistant.io/integrations/fully_kiosk/) ARCADE could call Fully's REST admin directly (unv).

## Macs
- AirPlay Receiver: System Settings > General > AirDrop & Continuity; "Allow AirPlay for" Current User / Anyone on the Same Network, optional password. [Apple](https://support.apple.com/guide/mac-help/mchld7e543a0) Only Apple senders speak to it natively, so a poor fit.
- Better: a small PORTAL agent (Rust + `wry`/Tauri webview, borderless always-on-top window) holding an outbound WebSocket to ARCADE; receives `{show:{url}}` / `{clear}`. WKWebView renders HTML, images, PDF. Pairing: one-time PIN/QR from ARCADE, per-display token in Keychain. Outbound connection avoids firewall prompts and reconnects after sleep.
- No-agent fallback: SSH `open <url>` (Remote Login needed).

## Robot display
- Pi: Chromium `--kiosk` on a display page served by ARCADE (`/d/<id>`), WebSocket swaps img/iframe/PDF.js, idle screen, reconnect with backoff. Same page as the Mac window and wall tablets, so one front end.
- ESP32: no browser; ARCADE pre-renders to the panel size and colour depth (e.g. 480x320 RGB565, dithered for e-ink); device polls `GET /display/<id>/current` or subscribes via MQTT; draw with LVGL.

## Formats
| Target | Image | PDF | HTML |
|---|---|---|---|
| Cast DMR / DLNA / HA play_media | yes | rasterize | no |
| Browser page / Fully / browser_mod / Mac agent / Pi kiosk | yes | PDF.js or rasterize | yes |
| ESP32 | pre-rendered bitmap | pre-render | pre-render |

## Recommended layers
1. Display page + `/m/<token>/<file>`: covers Mac, robot Pi, tablets, any browser. Pairing by per-display token.
2. TVs: Cast DMR via `rust_cast` with rasterized pages; or HA `play_media` for non-Cast TVs already in HA.
3. Fully Kiosk / browser_mod for tablets outside PORTAL.
4. DLNA (`upnp-client`) for stubborn TVs; custom Cast receiver only if HTML/zoom on a TV matters; AirPlay only if an Apple TV appears.
Always: image fallback for every item, signed short-TTL URLs, LAN-only bind, one current item per display, audit log.

## Display registry sketch
```
Display { id, aliases[], room, kind: Tv|Mac|Robot|Tablet|Embedded,
  driver, caps{image,pdf,html,video,max_w,max_h,color}, addr?, auth_ref,
  status{online,last_seen,current?: ShowState},
  pairing{paired_at,method,token_hash}, policy{allowed_sources,confirm,idle_timeout_s} }
Driver = BrowserPage{ws} | Cast{uuid,ip,app} | Dlna{udn,control_url}
       | HaMediaPlayer{entity_id} | HaBrowserMod{browser_id}
       | FullyKiosk{host,port} | Airplay{via} | Esp32Pull{id}
ShowState { item_id, page, render_url, shown_at, expires_at, requested_by }
Commands: show(display,item,page?,mode) / clear(display) / list()
```
Name resolution: Claude's "Living Room TV" maps via `aliases`; ARCADE picks the richest format `caps` allows, falling back html -> png.
