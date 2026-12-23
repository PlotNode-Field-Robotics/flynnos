---
id: flynnosd.ha_registry
kind: settings
summary: The [ha_registry] part of the service settings: read Home Assistant's device, floor and area lists to suggest assets and fill in your places
spec_hash: 1368741679596805
---

# flynnosd.ha_registry

The `[ha_registry]` part of the service settings (`flynnosd.toml`) lets FlynnOS read Home Assistant's lists of devices, areas and floors. You touch it when you want your Home Assistant devices to turn up in FlynnOS as suggested assets, and your Home Assistant floors and areas to become a first draft of your places.

It only reads Home Assistant and never writes to it. In FlynnOS it does two things:

- Each Home Assistant device that has no asset yet is added as an unconfirmed asset, which you then confirm or ignore in the review stack. Its make, model, name and firmware come across, the area goes in the notes, and the Home Assistant device id is kept so a confirmed asset links back to its Home Assistant page. A device that already has an asset, even an ignored one, is never suggested again.
- Floors and areas are imported as places, once (see `places`).

It is off by default, and while it is off nothing connects anywhere.

Be careful with the token. Home Assistant only lets administrators list its registries, so this part needs an administrator's token. That is why it has its own token file, apart from the non-admin one that `[ha_read]` uses. Keep the file closed to everyone but the service.

The connection is plain `ws://`, so use Home Assistant on your own network. The service only sends the login and three list reads.

To change a setting safely, edit `flynnos.toml` (there these keys go under `[service.ha_registry]`), run `flynnos check`, then `flynnos apply`. Every setting here is read when the service starts, so a change needs a restart: `flynnos apply --restart` does it. A value that is not allowed is refused by the check, and the service will not start with it. If a read fails, the service keeps running, logs `home assistant registry not read` with the reason, and tries again after 5 minutes.

## Example

```toml
[ha_registry]
enabled = true
host = "ha.example"
port = 80
token_file = "/etc/flynnos/ha-registry-token"
```

## Settings

### ha_registry.enabled
<!-- gem: config-key/flynnosd.ha_registry.enabled | fa7bb4660c1c909c -->

Value: true or false, default false; read Home Assistant's device, area and floor registries (read-only) to suggest assets and import places

Turns on reading Home Assistant's device, area and floor lists. The default is `false`. When `true`, `host`, `port` and `token_file` must all be set. Off by default means Home Assistant is not contacted until you have set up the token on purpose.

```toml
[ha_registry]
enabled = true
host = "ha.example"
port = 80
token_file = "/etc/flynnos/ha-registry-token"
```

### ha_registry.host
<!-- gem: config-key/flynnosd.ha_registry.host | 628839c42c5f2876 -->

Value: string, required when enabled; Home Assistant's host name or address (plain ws, LAN only)

The name or address of Home Assistant on your network. Letters, digits and `. - _ :` only. There is no default: it is required when `enabled` is `true`. This part has its own connection settings so that it can use its own token.

```toml
[ha_registry]
host = "ha.example"
```

### ha_registry.port
<!-- gem: config-key/flynnosd.ha_registry.port | c566cbaf1ab3b387 -->

Value: integer 1 to 65535, required when enabled, no default; the port Home Assistant serves on

The port the registry reader connects to on the Home Assistant box. Use the same number as `[ha_read]` port if you set both, since it is the same Home Assistant. Whole number 1 to 65535, required when `enabled` is `true`, and no default on purpose (a Yellow serves on 80, other installs on 8123).

```toml
[ha_registry]
port = 8123
```

### ha_registry.token_file
<!-- gem: config-key/flynnosd.ha_registry.token_file | 1e3764c306fdda8f -->

Value: absolute path, required when enabled; a file holding only a long-lived token of an administrator user in Home Assistant (the registry lists need it), not readable by group or others

The absolute path of a file that holds an administrator's Home Assistant token and nothing else. There is no default: it is required when `enabled` is `true`. The token itself is never written in the settings.

Create a long-lived token for an administrator user, and put it in that file on the machine that runs FlynnOS. Make the file belong to the user the service runs as and closed to everyone else (`chown flynnos`, `chmod 600`). The reader will not start if the file belongs to another user, if group or others have any rights on it, if it is not a plain file (a link is refused too), if it is empty or longer than 4096 bytes, if it is not text, or if it holds spaces or more than one line. The token is sent only in the login message and never logged. Do not point this at the file of `[ha_read]`: that token is deliberately not an administrator's.

```toml
[ha_registry]
token_file = "/etc/flynnos/ha-registry-token"
```

### ha_registry.places
<!-- gem: config-key/flynnosd.ha_registry.places | d5feaf7e77891846 -->

Value: true or false, default true; import Home Assistant's floors and areas as places, once (after that FlynnOS is the source)

Whether to import Home Assistant's floors and areas as FlynnOS places. The default is `true`. A floor becomes a place of type `area`, and an area becomes a `room` inside its floor. A place you already have with the same name in the same spot is adopted, not doubled. Each place made or adopted gets a Home Assistant id. Once any place has one, the import never runs again, so FlynnOS is the source after that. A place the import made that you voided is not made again. Nothing is written to Home Assistant. Set it to `false` if you would rather lay out your places yourself. Suggested assets are not affected.

```toml
[ha_registry]
places = false
```

### ha_registry.every_min
<!-- gem: config-key/flynnosd.ha_registry.every_min | 0bf6d0030e8134f1 -->

Value: integer 5 to 10080, default 360; minutes between looks for new Home Assistant devices to suggest

Minutes between looks for new Home Assistant devices to suggest. A whole number from 5 to 10080 (a week). The default is `360`. At most 50 new suggestions are made per look, so new devices turn up in the review stack without flooding it. Lower it only if you add devices often and want them sooner.

```toml
[ha_registry]
every_min = 60
```

## See also

- [ha_read](../settings/flynnosd.ha_read.md): the other Home Assistant reader, with a non-admin token
- [Assets](../web-screen/assets.md): where suggested assets are confirmed
- [Review](../web-screen/review.md): the review stack
