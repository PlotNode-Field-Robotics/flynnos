---
id: flynnosd.portal
kind: settings
summary: The [portal] part of the service settings: turn the Portal on, name its address, and choose who may reach it
spec_hash: dbb126d2b59bfb1f
---

# flynnosd.portal

The `[portal]` part of the service settings (`flynnosd.toml`) turns on the Portal, the web app where you read and change FlynnOS, and says how it is reached. With no `[portal]` part there is no Portal. In `flynnos.toml` the same keys go under `[service.portal]`.

Only `listen` is required. Every setting here is read when the service starts, so a change needs a restart: `flynnos apply --restart` does it. A value that is not allowed stops the service from starting, and the message names the key.

## Example

```toml
[portal]
listen = "127.0.0.1:8791"
hosts = ["portal.example"]
web_dir = "/srv/flynnos-portal/current"
show = true
```

## Settings

### portal.listen
<!-- gem: config-key/flynnosd.portal.listen | a32ca89c408c3d75 -->

Value: address, required in [portal]; loopback only (127.0.0.1:PORT); [portal] absent = no Portal listener

Turns the Portal on and says the address it listens on. It must be an address on this machine, like `127.0.0.1:8791`; any other address stops the service starting. People reach the Portal through the web server in front of it (Caddy), never straight. Everything except the health check, the build number and the sign-in steps needs a signed-in passkey session.

```toml
[portal]
listen = "127.0.0.1:8791"
```

### portal.hosts
<!-- gem: config-key/flynnosd.portal.hosts | f1aeff6cd3f023b4 -->

Value: list of up to 8 host names, default none (loopback names only); any other Host header is refused with 421; the first name is the sign-in host (the passkey relying party, https://NAME), and with none no one can sign in

The names people use to reach the Portal, such as `portal.example`. A request that names anything else, apart from `localhost`, `127.0.0.1` and `[::1]`, is refused (error 421). That stops a web page on another site from reaching the Portal through your own browser. Write names only, with no `https://` or port: up to 8, in letters, digits, dots and dashes.

The first name is the sign-in name. Passkeys are made for it, and the Portal's address is `https://` plus that name. With no names nobody can sign in. The web server in front must pass the name through unchanged. A change made from a page on any other site is refused (error 403).

```toml
[portal]
listen = "127.0.0.1:8791"
hosts = ["portal.example"]
```

### portal.web_dir
<!-- gem: config-key/flynnosd.portal.web_dir | 6afef7605729d782 -->

Value: absolute path, default none: the web build in use; its build.json names the build id /api/v1/build reports

The folder of the web build now in use. The service reads `build.json` in it and tells the app which build is current, so an old copy of the app in a browser can offer an update. Optional. It must be an absolute path. Without it the Portal cannot tell a browser that it is behind.

```toml
[portal]
listen = "127.0.0.1:8791"
web_dir = "/srv/flynnos-portal/current"
```

### portal.show
<!-- gem: config-key/flynnosd.portal.show | daa22189185109a0 -->

Value: bool, default true: "Show me" (FT-283); show requests appended to <data>/show/requests.jsonl go to the open Portal tabs as a show event (look-only pages only, at most one per 2 s and 30 an hour); false = the file is not read

Lets Claude put a Portal page on the tab you have open ("Show me"). `true` is the default. With `false` no tab is ever moved by a request, and the service does not read requests at all.

A request is one line of JSON added to `show/requests.jsonl` in the data folder. Only look-only pages can be shown: Home, Search, Assets, GitHub, Views and an item's page. The Portal never moves your tab to anything that can change something. At most one page goes out every 2 seconds and 30 in an hour. You can stop a tab following with Stop following in the top bar.

```toml
[portal]
listen = "127.0.0.1:8791"
show = false
```

### portal.extension_ids
<!-- gem: config-key/flynnosd.portal.extension_ids | 355dab902ec00ede | unchanged: the page already said 30 minutes; only the code's own help line was wrong -->

Value: list of up to 4 Chrome extension ids (32 letters a to p), default none: the extensions that may open the authorize page and get a 30-minute scoped token after a passkey tap; none = no extension can connect

The FlynnOS Chrome extensions that may connect to the Portal. Each entry is the extension's id: 32 letters from `a` to `p`, as `chrome://extensions` shows it. Up to 4. The default is none, and then no extension can connect.

An extension asks to connect, the Portal shows what it may do, and you approve with one passkey tap. It gets a token that lasts 30 minutes, works only on the extension routes, and holds only three rights: `capture`, `codex-upload` and `digest-read`. There is no refresh. When it ends, connect again. Ending a token under Security, or taking its id off this list and restarting, stops it.

```toml
[portal]
listen = "127.0.0.1:8791"
extension_ids = ["abcdefghijklmnopabcdefghijklmnop"]
```

### portal.code_folder
<!-- gem: config-key/flynnosd.portal.code_folder | b6e0005835f0dc51 -->

Value: absolute folder path, default none: where a ticket's Claude Code link opens its session; none = the item answer has no code_link

The folder on your own computer where a link from a ticket would start a Claude Code session. With it set, the server's answer for each ticket carries a `code_link` that opens Claude Desktop with a short, unsent prompt: call `brief`, then work on that ticket. The prompt holds ids only, never a title or any ticket text. The folder must be an absolute path with no `..`. Optional.

The web Portal does not show this link yet, so today only other programs reading the ticket's answer use it.

```toml
[portal]
listen = "127.0.0.1:8791"
code_folder = "/work/repo"
```

### portal.cert_dir
<!-- gem: config-key/flynnosd.portal.cert_dir | b9533c191e5af68b -->

Value: absolute folder path, default none: Caddy's certificate storage (its `certificates` folder); set, /health reports the Portal certificate's days left under portal_cert, read from the public .crt files only

The folder where Caddy keeps the certificates it gets for the Portal, so the service can warn you before one runs out. Optional, and an absolute path. With it set, the health check reports the days left, as `{"state":"ok","days_left":61}`, for the names in `hosts`. Without `hosts` it reports `missing`.

The service reads only the public `.crt` files, never a `.key`. `state` is `ok`, `warn`, `expired`, `missing` or `unreadable`. Anything but `ok` also shows in `flynnosd status` and in the log, at start and then hourly. Caddy renews early, so a warning usually means a renewal is failing.

```toml
[portal]
listen = "127.0.0.1:8791"
hosts = ["portal.example"]
cert_dir = "/var/lib/caddy/.local/share/caddy/certificates"
```

### portal.cert_warn_days
<!-- gem: config-key/flynnosd.portal.cert_warn_days | 78a2cc0931d5ce14 -->

Value: whole number 1 to 60, default 14: /health, flynnosd status and the service log warn when the Portal certificate has fewer days left

How few days a certificate may have left before the health check says `warn`. A whole number from 1 to 60. The default is 14. It does nothing without `cert_dir`. Raise it to hear about a failing renewal sooner.

```toml
[portal]
listen = "127.0.0.1:8791"
cert_dir = "/var/lib/caddy/.local/share/caddy/certificates"
cert_warn_days = 21
```

## See also

- [Security](../web-screen/security.md): where you end an extension's token
- [Help](../web-screen/help.md): the manual screen
