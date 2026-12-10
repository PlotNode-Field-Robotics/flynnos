---
id: flynnosd.ha_export.install_unit
kind: config-key
summary: flynnosd config key `ha_export.install_unit`
spec_hash: 6055416110da7cd0
---

# flynnosd.ha_export.install_unit

The name of one systemd service that installs the latest signed FlynnOS build. Setting it turns on the **Install** button in Home Assistant. Leave it out (the default) and there is no button, and FlynnOS subscribes to nothing at all.

Example:

```toml
[ha_export]
install_unit = "flynnos-update.service"
latest_file = "/var/lib/flynnos/arcade-latest"
```

What it adds is one **update** entity on the ARCADE FlynnOS device. It shows the installed build against the latest one. Pressing Install in Home Assistant sends one fixed message, `INSTALL`, on one topic, `<topic_prefix>/update/install`. That is the only inbound MQTT command FlynnOS has, and it controls no device:

- any other topic, any other payload (even `install` in lower case, or with a space after it), a retained message and a redelivered one are all ignored without a trace;
- a press when no newer build is known does nothing, and so does a second press within ten minutes of the first;
- a real press runs `systemctl start --no-block <unit>` and nothing else. The unit should run the update script, which installs only the latest signed build, checks the checksum and the build attestation itself, and puts the old binaries back if the new ones do not come up. FlynnOS never installs anything on its own say-so, and your own press needs no approval.

The name must end in `.service`, use only letters, digits and `- _ . @`, and not start with `-`. A bad name stops flynnosd from starting, with a message naming this key. Changing it needs a restart of flynnosd. The user flynnosd runs as must be allowed to start that one unit (for example a polkit rule for it); that is set up on the box, not here.

The broker link is plain TCP and the press is a fixed word, so anyone who can publish to that topic can press Install (it still installs only the latest signed build, at most once in ten minutes). Limit publishing on `<topic_prefix>/update/install` to Home Assistant's own broker user with a broker ACL.

Turning it off again removes the update entity from Home Assistant at the next start.

Why: Updating ARCADE from the Home Assistant screen you already have open beats finding a terminal. Keeping the command to one topic and one word means a stray or hostile message on the broker cannot make the box do anything else.
