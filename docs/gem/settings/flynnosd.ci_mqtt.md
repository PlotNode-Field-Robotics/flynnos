---
id: flynnosd.ci_mqtt
kind: settings
summary: The [ci_mqtt] part of the service settings: show live CI (queued runs, running jobs, red or green builds) in Home Assistant
spec_hash: 7e5db050adddce9e
---

# flynnosd.ci_mqtt

The `[ci_mqtt]` part of the service settings (`flynnosd.toml`) puts live build facts into Home Assistant: how many CI runs are queued or running, which jobs are running, and whether each workflow on the main branch is passing or failing. You touch it when you want to glance at Home Assistant and see if the build is busy or red, without opening GitHub.

It is off by default. While it is off, nothing connects anywhere and nothing is read.

Privacy comes first. Repository names, workflow names, job names and runner labels are sent to the broker and kept there (retained). Anyone the broker lets read those topics can read them. Give the CI broker user, and its topics, only the access you want. The link to the broker is plain MQTT with no TLS, so use a broker on your own network.

The data comes from PERISCOPE's saved state (`state.json`). This part never talks to GitHub itself, and only repositories PERISCOPE has finished polling at least once are published.

To change a setting safely, edit `flynnos.toml` (there these keys go under `[service.ci_mqtt]`), run `flynnos check`, then `flynnos apply`. Every setting here is read when the service starts, so a change needs a restart: `flynnos apply --restart` does it. A value that is not allowed is refused by the check, and the service will not start with it. If the publisher itself cannot start (for example the password file has the wrong owner), the service keeps running and writes the reason to its log as `ci mqtt off`.

## Example

```toml
[ci_mqtt]
enabled = true
host = "mqtt.example"
username = "flynnos-ci"
password_file = "/etc/flynnos/mqtt-ci-password"
state_file = "/var/lib/flynnos-periscope/state.json"
```

## Settings

### ci_mqtt.enabled
<!-- gem: config-key/flynnosd.ci_mqtt.enabled | 4611e9a59af77256 -->

Value: true or false, default false; publish live CI (from PERISCOPE) to Home Assistant over MQTT

Turns the CI publisher on. The default is `false`. With `true`, `host` must be set, and the service reads PERISCOPE's saved state every `interval_s` seconds and publishes it.

For each watched repository it sends how many runs are queued and in progress, which jobs are running (name, workflow and runner label, never the runner's own name), and the colour of each workflow on the main branch (`passing` or `failing`). Only values PERISCOPE really measured are sent. Hosted runners have no machine metrics, so none are shown. The list of running jobs shows as unknown, not as zero, unless PERISCOPE read the jobs of every unfinished run in its last poll.

```toml
[ci_mqtt]
enabled = true
host = "mqtt.example"
```

### ci_mqtt.host
<!-- gem: config-key/flynnosd.ci_mqtt.host | f9c70f907100b915 -->

Value: string, required when enabled; the MQTT broker's host name or address (plain MQTT, no TLS)

The broker's host name or address. There is no default: it is required when `enabled` is `true`. Letters, digits and `. - _ :` only. The link is plain MQTT with no TLS, meant for a broker on your own network, such as the Mosquitto add-on on the Home Assistant box.

```toml
[ci_mqtt]
host = "mqtt.example"
```

### ci_mqtt.port
<!-- gem: config-key/flynnosd.ci_mqtt.port | 5a0a81175307867c -->

Value: integer 1 to 65535, default 1883; the broker's port

The broker's TCP port, a whole number from 1 to 65535. The default is `1883`, the usual plain MQTT port. Change it only if your broker listens somewhere else.

```toml
[ci_mqtt]
port = 1884
```

### ci_mqtt.username
<!-- gem: config-key/flynnosd.ci_mqtt.username | 5721651d9f69b0ac -->

Value: string, default none; the broker login (the password comes from password_file)

The broker login name. The default is none, for a broker that lets anonymous clients in. The password is not here: it comes from `password_file`. A separate user for CI lets you give it publish rights on its own topics only, and take them away without touching anything else.

```toml
[ci_mqtt]
username = "flynnos-ci"
```

### ci_mqtt.password_file
<!-- gem: config-key/flynnosd.ci_mqtt.password_file | 296338011e79c84c -->

Value: absolute path, default none; a file holding only the broker password, not readable by group or others (needs username)

The path of a file that holds the broker password and nothing else. The default is none. It needs `username` set too, because MQTT has no password without a user. The password itself is never written in the settings.

Make the file belong to the user the service runs as and closed to everyone else (`chown flynnos`, `chmod 600`). The publisher will not start if the file belongs to another user, if group or others have any rights on it, if it is not a plain file, if it is empty or longer than 4096 bytes, or if it is not text. The password is read once when the service starts, and it is never logged or shown by any command.

```toml
[ci_mqtt]
username = "flynnos-ci"
password_file = "/etc/flynnos/mqtt-ci-password"
```

### ci_mqtt.topic_prefix
<!-- gem: config-key/flynnosd.ci_mqtt.topic_prefix | da4bb75a4fcde349 -->

Value: string, default flynnos/ci; the state and availability topics sit under it (no wildcards, no leading or trailing /)

Where the published topics live. Each repository's state goes to `<prefix>/<repo>/state`, and the overall availability goes to `<prefix>/availability`. The default is `flynnos/ci`. Plain levels only: no `+` or `#`, no empty level, not starting with `$`. Change it to keep CI topics apart from other things on the same broker, such as the ARCADE status topics of `[ha_export]`.

```toml
[ci_mqtt]
topic_prefix = "home/arcade/ci"
```

### ci_mqtt.discovery_prefix
<!-- gem: config-key/flynnosd.ci_mqtt.discovery_prefix | cf54cf48024399f3 -->

Value: string, default homeassistant; Home Assistant's MQTT discovery prefix

Home Assistant's MQTT discovery prefix. The default is `homeassistant`, which is what Home Assistant listens on unless you changed it. The sensors are announced under `<prefix>/sensor/...`, one Home Assistant device per repository. Change it only if you changed the prefix in Home Assistant's MQTT settings. The same rules as `topic_prefix` apply.

```toml
[ci_mqtt]
discovery_prefix = "homeassistant"
```

### ci_mqtt.interval_s
<!-- gem: config-key/flynnosd.ci_mqtt.interval_s | 4bbf98911e85cf1b -->

Value: integer 15 to 3600, default 60; seconds between reads and publishes of PERISCOPE's saved state

How many seconds pass between reads of PERISCOPE's saved state and publishes to the broker. A whole number from 15 to 3600. The default is `60`, fresh enough for a build status and light on the broker. Reading more often than PERISCOPE polls GitHub only repeats the same numbers: it does not make them fresher.

```toml
[ci_mqtt]
interval_s = 30
```

### ci_mqtt.stale_after_s
<!-- gem: config-key/flynnosd.ci_mqtt.stale_after_s | c1b8cf187f5729c0 -->

Value: integer 60 to 86400, default 600, at least twice interval_s; a repository whose last PERISCOPE poll is older than this, or failed, is shown as unavailable and no state is published for it

How old a repository's last PERISCOPE poll may be before its data counts as stale. A whole number from 60 to 86400, and at least twice `interval_s`. The default is `600`. Keep it a few times PERISCOPE's own poll interval.

Each repository is judged alone. A stale repository, or one whose last poll failed, publishes no state and its sensors show as unavailable, while the other repositories carry on. An old colour is never passed off as live. The same number is the sensors' `expire_after`, so Home Assistant also marks them unavailable if the publisher itself stalls.

```toml
[ci_mqtt]
interval_s = 60
stale_after_s = 1800
```

### ci_mqtt.state_file
<!-- gem: config-key/flynnosd.ci_mqtt.state_file | 076337a47c416049 -->

Value: absolute path, default [sextant].periscope_state; PERISCOPE's saved state.json

The absolute path of PERISCOPE's saved `state.json`. If you leave it out, the service uses `[sextant].periscope_state`, the file that the `github` lines of `brief` are built from. When `enabled` is `true`, one of the two must be set, or the publisher does not start. The file is only read, never written.

```toml
[ci_mqtt]
state_file = "/var/lib/flynnos-periscope/state.json"
```

## See also

- [brief](../mcp-tool/brief.md): its `github` lines read the same saved PERISCOPE state
- [ha_export](../settings/flynnosd.ha_export.md): the other Home Assistant publisher, for ARCADE status
