---
id: flynnosd.ha_export
kind: settings
summary: The [ha_export] part of the service settings: show how ARCADE and FlynnOS are doing in Home Assistant
spec_hash: 0deb771557cc3a52
---

# flynnosd.ha_export

The `[ha_export]` part of the service settings (`flynnosd.toml`) sends a status summary of FlynnOS to Home Assistant over MQTT. You touch it when you want to keep an eye on ARCADE from Home Assistant, with alerts and an optional Install button, when you are not looking at FlynnOS itself.

It is off by default. While it is off, nothing connects anywhere. Only counts, states and dates leave, never a ticket's title or text.

What it makes is one Home Assistant device, **ARCADE FlynnOS**, set up by MQTT discovery:

- Service and backup health, and the build and uptime of FlynnOS.
- Five summary sensors: **Needs you** (open tickets waiting on you), **Due today** and **Overdue** (by due date, in your home time zone), **Next due** (the earliest due date not yet overdue) and **Backup age** (hours since the newest Sea backup). When a value is not known it shows as unknown, never as 0.
- **Health problems** and **Something is down**: how many Up targets are down, have a failed key or have gone stale. Unknown when no target is listed.
- **Alert**, an event with two types, `needs_you` and `something_down`. It fires when the count of tickets waiting on you, or of targets in trouble, goes up. It carries a type and a count, never a name, and is never retained, so a restart does not replay it. Starting FlynnOS is not an event.
- One extra device for each asset you have confirmed and switched on with its **show in HA** field. It shows make, model, lifecycle word and the numeric meters, plus the `firmware` and `version` text meters. Serial numbers, plates, VINs, prices, notes and map positions never leave. At most 50 assets are shown. If you switch **show in HA** off while the service runs, the device and its last readings are removed from the broker.

Everything is sent with plain MQTT, no TLS, so point it at a broker on your own network. It only publishes. It subscribes to nothing unless you set `install_unit`.

To change a setting safely, edit `flynnos.toml` (there these keys go under `[service.ha_export]`), run `flynnos check`, then `flynnos apply`. Every setting here is read when the service starts, so a change needs a restart: `flynnos apply --restart` does it. A value that is not allowed is refused by the check, and the service will not start with it. If the publisher cannot start (for example the password file has the wrong owner), the service keeps running and logs `home assistant export off` with the reason.

## Example

```toml
[ha_export]
enabled = true
host = "mqtt.example"
username = "flynnos"
password_file = "/etc/flynnos/mqtt-password"
portal_url = "https://portal.example.test/"
```

## Settings

### ha_export.enabled
<!-- gem: config-key/flynnosd.ha_export.enabled | f243ee5fe3c4e09c -->

Value: true or false, default false; publish FlynnOS status to Home Assistant over MQTT

Turns the Home Assistant status publisher on. The default is `false`. With `true`, `host` must be set. Off by default means a fresh install never talks to a broker you did not name.

```toml
[ha_export]
enabled = true
host = "mqtt.example"
```

### ha_export.host
<!-- gem: config-key/flynnosd.ha_export.host | 26b2338a61e3fbd1 -->

Value: string, required when enabled; the MQTT broker's host name or address (plain MQTT, no TLS)

The MQTT broker to send to: a host name or an address. There is no default; it is required when `enabled` is `true`. Letters, digits and `. - _ :` only. The link is plain MQTT with no TLS. Do not point it across the internet. The broker is usually the Mosquitto add-on of Home Assistant, so FlynnOS never needs a Home Assistant login.

```toml
[ha_export]
host = "mqtt.example"
```

### ha_export.port
<!-- gem: config-key/flynnosd.ha_export.port | fffb696f40d567d8 -->

Value: integer 1 to 65535, default 1883; the broker's port

The broker's TCP port, a whole number from 1 to 65535. The default is `1883`, the usual plain MQTT port. Change it only if you moved your broker.

```toml
[ha_export]
port = 1884
```

### ha_export.username
<!-- gem: config-key/flynnosd.ha_export.username | 487b9b278c632749 -->

Value: string, default none; the broker login (the password comes from password_file)

The login name for the broker. The default is none, for a broker that lets anonymous clients in. The password is not here: it comes from `password_file`. A separate login for FlynnOS lets you give it publish rights on its own topics only, and take them away without touching anything else.

```toml
[ha_export]
username = "flynnos"
```

### ha_export.password_file
<!-- gem: config-key/flynnosd.ha_export.password_file | 8b40154403aab4ce -->

Value: absolute path, default none; a file holding only the broker password, not readable by group or others (needs username)

The path of a file that holds the broker password and nothing else. The default is none. It needs `username` set too. The password itself is never written in the settings, and `flynnos.toml` refuses a password written inline.

Make the file belong to the user the service runs as and closed to everyone else (`chown flynnos`, `chmod 600`). The publisher will not start if the file belongs to another user, if group or others have any rights on it, if it is not a plain file, if it is empty or longer than 4096 bytes, or if it is not text. The password is read once when the service starts, and it is never logged or shown by any command.

```toml
[ha_export]
username = "flynnos"
password_file = "/etc/flynnos/mqtt-password"
```

### ha_export.topic_prefix
<!-- gem: config-key/flynnosd.ha_export.topic_prefix | a6a9452f8f2df08d -->

Value: string, default flynnos/arcade; the state and availability topics sit under it (no wildcards, no leading or trailing /)

Where FlynnOS publishes its state: `<prefix>/state` every 60 seconds, `<prefix>/services` every 30 seconds and `<prefix>/availability` (online or offline, with a last will). The default is `flynnos/arcade`. Plain levels only: no `+` or `#`, no empty level, not starting with `$`. Change it to keep these topics apart from others on the broker, or to run a second box under another prefix.

```toml
[ha_export]
topic_prefix = "home/arcade/flynnos"
```

### ha_export.discovery_prefix
<!-- gem: config-key/flynnosd.ha_export.discovery_prefix | e86f0e1ff0bb064e -->

Value: string, default homeassistant; Home Assistant's MQTT discovery prefix

Home Assistant's MQTT discovery prefix, where each entity's retained setup is published. The default is `homeassistant`, which is also Home Assistant's own default. Change it only if you changed it in Home Assistant's MQTT settings. The same rules as `topic_prefix` apply.

```toml
[ha_export]
discovery_prefix = "homeassistant"
```

### ha_export.portal_url
<!-- gem: config-key/flynnosd.ha_export.portal_url | 376da4101c343f7a -->

Value: https URL, default none; the Portal's address, shown as the Visit link on the FlynnOS device page in Home Assistant (no query, no fragment, no login in it; none means no link)

The Portal's web address, so the **ARCADE FlynnOS** device page in Home Assistant gets a **Visit** link that opens it. The default is none, and then the page has no link.

The rule is strict. It must be `https`, a plain host name with an optional port, and nothing after a `?` or a `#`. A login in the address (`https://user:pw@...`) is refused. Anyone who can open the device page can see this link, so nothing secret may be in it. Home Assistant picks up a change after the service restarts.

```toml
[ha_export]
portal_url = "https://portal.example.test:8443/home"
```

### ha_export.install_unit
<!-- gem: config-key/flynnosd.ha_export.install_unit | 6055416110da7cd0 -->

Value: systemd service name like flynnos-update.service, default none; turns on the Install button in Home Assistant, which starts this one unit (the one inbound MQTT command); none means FlynnOS subscribes to nothing

Danger first: this lets a message on your broker start an install. Anyone who can publish to `<topic_prefix>/update/install` can press Install. It installs only the latest signed build, and at most once in ten minutes, but you should still limit publishing on that topic to Home Assistant's own broker user with a broker rule.

It names one systemd service that installs the latest signed FlynnOS build, for example `flynnos-update.service`. Setting it turns on the **Install** button in Home Assistant: one **update** entity on the ARCADE FlynnOS device that shows the installed build against the latest. The default is none, and then there is no button and FlynnOS subscribes to nothing.

Pressing Install sends one fixed message, `INSTALL`, on `<topic_prefix>/update/install`. That is the only message FlynnOS listens for, and it controls no device. Any other topic or text (even `install` in lower case), a retained message and a redelivered one are ignored without a trace. A press when no newer build is known does nothing, and so does a second press within ten minutes of the first. A real press runs `systemctl start --no-block <unit>` and nothing else. The unit should run your update script, which installs only the latest signed build and checks it.

The name must end in `.service`, use only letters, digits and `- _ . @`, and not start with `-`. The user the service runs as must be allowed to start that one unit; that is set up on the box, not here. It takes a polkit rule that lets user `flynnos` do `start` on that unit only (action `org.freedesktop.systemd1.manage-units`). `sudo` cannot work, since the service may not gain privileges. Without the rule a press starts nothing, and the service log says so. A broker that is not on ARCADE itself also has to be in `[ssh] allow_addresses`, followed by `sudo flynnosd install`, or the service unit blocks it. Turning the setting off removes the update entity from Home Assistant at the next start.

```toml
[ha_export]
install_unit = "flynnos-update.service"
latest_file = "/usr/local/share/flynnos/arcade-latest"
```

### ha_export.latest_file
<!-- gem: config-key/flynnosd.ha_export.latest_file | f7c9dcae9bef6b0d -->

Value: absolute path, default /usr/local/share/flynnos/arcade-latest when install_unit is set; a file holding `<short sha> <build epoch>` of the newest signed build, so Home Assistant can show installed against latest (needs install_unit)

The absolute path of a small file that names the newest signed FlynnOS build, so the update entity can show installed against latest. It needs `install_unit`; on its own it is refused. With `install_unit` set the default is `/usr/local/share/flynnos/arcade-latest`, the file `scripts/arcade-update.sh` writes, so you rarely set this.

The file holds one line in the same form the update script leaves for the installed build: a commit hash and the build time as a Unix timestamp, like `abc1234def 1700000000`. Only the first seven characters of the hash are shown. FlynnOS only reads it. The update script writes it once it has downloaded and verified a newer build, before installing, so a build that is held or has to be tried again stays offered. When a newer build is on the failed list, the script writes the installed build instead, with the failed hash as a third word: nothing is offered, and the entity's release summary names the failed build. The new script reaches ARCADE only when you copy it there by hand (`deploy/arcade-update/README.md`).

With no file, or one that cannot be read, the latest build is unknown: the entity says so, offers no Install, and never claims to be up to date on a guess. A build that is not newer than the installed one (by build time) is not offered either.

```toml
[ha_export]
install_unit = "flynnos-update.service"
latest_file = "/usr/local/share/flynnos/arcade-latest"
```

## See also

- [ci_mqtt](../settings/flynnosd.ci_mqtt.md): the second publisher, for live CI
- [notify](../settings/flynnosd.notify.md): the phone alert path that uses the Alert event
- [Assets](../web-screen/assets.md): where **show in HA** is switched on for an asset
