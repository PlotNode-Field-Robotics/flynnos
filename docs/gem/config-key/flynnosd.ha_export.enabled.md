---
id: flynnosd.ha_export.enabled
kind: config-key
summary: flynnosd config key `ha_export.enabled`
spec_hash: f243ee5fe3c4e09c
---

# flynnosd.ha_export.enabled

Turns the Home Assistant status publisher on. It is off by default, and while it is off nothing connects anywhere.

Example:

```toml
[ha_export]
enabled = true
host = "mqtt.example"
```

What it publishes is one Home Assistant device, **ARCADE FlynnOS**, made by MQTT discovery. Besides service and backup health it carries five summary sensors, counts and one date only (never a ticket's title or text):

- **Needs you**: open tickets waiting on you.
- **Due today** and **Overdue**: open tickets by their due date, in your home time zone.
- **Next due**: the earliest due date of an open ticket that is not yet overdue, or unknown when there is none.
- **Backup age**: hours since the newest Sea backup, or unknown when there has never been one.

An unknown shows as "unknown" in Home Assistant, never as 0.

Also on that device:

- **Health problems** and **Something is down**: how many Up-list targets are down, have a failed key or have gone stale, and a problem flag to hang an alarm on. Unknown, never 0, when no target is listed. Targets that are switched off or still updating are not problems.
- **Alert**, an event entity with two event types, `needs_you` and `something_down`. It fires when the count of tickets waiting on you, or of targets in trouble, goes **up**, so a Home Assistant automation can react (a lamp, a phone message). An event carries the type and a count, never a ticket or target name, and is never retained, so a restart does not replay it. Starting FlynnOS is not an event.

Assets you have confirmed and switched **show in HA** on (the `show_in_ha` field) each become their own Home Assistant device, linked to this one and placed in the area named for the place the asset is in. A device shows the asset's make and model, its lifecycle word and its numeric meters (odometer, run hours and so on) with their units and when each was read, plus the `firmware` and `version` text meters. Serial numbers, plates, VINs, prices, notes and map positions never leave. Only you can switch **show in HA** on; an agent or a connector is refused. Switch it off while FlynnOS runs and the device and its last readings are removed from the broker; if FlynnOS is stopped when you switch it off, remove the stale device in Home Assistant yourself.

It only publishes, and it subscribes to nothing, unless you set `install_unit` (see that key): then it listens on one topic for one fixed word, and ignores everything else.

In `flynnos.toml` it sits under `[ha_export]`. Changing it needs a restart of flynnosd.

Why: You usually want to keep an eye on ARCADE from Home Assistant when you are not using FlynnOS for a day or two. Off by default means a fresh install never talks to a broker you did not name.
