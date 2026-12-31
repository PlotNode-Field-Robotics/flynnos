---
id: flynnosd.kora
kind: settings
summary: The [kora] part of the service settings: Kora, which takes Tentacle reports, groups problems into incidents and records what it would have done
spec_hash: ddb87c3576e58932
---

# flynnosd.kora

The `[kora]` part of the service settings (`flynnosd.toml`) runs Kora, the brain of device watch. Tentacles on your devices send it signed reports. Kora groups problems into incidents, works out which starter playbook fits, and writes down what it would have done. With `phone` on, it also sends a short list of problems to your phone. It keeps one ticket per problem: a problem that comes back counts on the ticket it has, and in warn mode on the one suggestion, until it has been over for eight days or it gets more urgent (a unit's suggestion that asked for a person, or only records, ends after two quiet days). Scoring a row does not stop the count: a row marked right, wrong or noise goes on counting its repeats, because you have judged that problem. A problem on several devices at once gets a row naming each device with its unit or disk, beside any row one of them already had; it counts on that row while it names them all, and a device or unit that joins while it lasts is added to that row (in act mode to its ticket, with a comment). A row you scored is not changed: the next one that joins brings a new row.

Everything runs in warn mode. Kora never changes anything on a device; it only records its plan, with the evidence, so you can mark each one Agreed, Missed, Wrong or Noise. Those marks become the scorecard for the review.

A new Tentacle is not trusted until you say so. Its key shows as waiting, and you accept it at the box with `sudo flynnosd owner kora accept <device> <fingerprint>`, after checking the fingerprint matches what the Tentacle prints (`tentacle pubkey` on the device shows it, and the Tentacle logs it when it starts). The device must already be a ready device record. A device waits on one new key at a time: while one key is waiting for it and still knocking, another key for the same device is refused, and one key can wait for only one device.

Some devices can't run a Tentacle, such as TV sticks. One that can, the watcher, may ask to report about them. That is a watcher grant. The watcher's own Tentacle sends a signed request naming the devices and how it looks at them (`probe`: is it answering; `ha_state`: its state in Home Assistant; `adb`: the read-only sweep). It waits until you accept it with `sudo flynnosd owner kora grant accept <watcher> <fingerprint>`, giving the whole fingerprint that `sudo flynnosd owner kora grants` lists. The accept prints the grant back: which devices, and how. A grant only lets the watcher report about those devices, never act on them or speak as them. A watched device can be in only one grant, and leaves it once it gets its own Tentacle key. A grant ends when the watcher's key is replaced or revoked (a key you accept again starts with no grants), and `sudo flynnosd owner kora grant revoke <watcher>` ends it at any time. The Portal lists the grants (`/api/v1/kora/grants`), and while a watcher is silent its devices show as unknown rather than each raising an alarm.

Log text from devices is outside data. Kora shows it, but never follows it as instructions.

To change a setting safely, edit `flynnos.toml` (there these keys go under `[service.kora]`), run `flynnos check`, then `flynnos apply`. Settings are read when the service starts, so a change needs a restart: `flynnos apply --restart` does it. A value that is not allowed is refused by the check.

## Example

```toml
[kora]
enabled = true
listen = "127.0.0.1:7841"
maps_dir = "/etc/flynnos/kora-maps"
```

## Settings

### kora.enabled
<!-- gem: config-key/flynnosd.kora.enabled | 93e24b1320ff9b29 -->

Value: true or false, default false; run Kora: the Tentacle ingest listener, incidents, the warn-mode planner, silence alerts and the scorecard

Turns Kora on: the listener that takes Tentacle batches, the incident engine, the warn-mode planner, silence alerts, tickets and the scorecard. Off by default; while it is off nothing listens and nothing is stored.

```toml
[kora]
enabled = true
```

### kora.listen
<!-- gem: config-key/flynnosd.kora.listen | 0e06fd004f8ceb3f -->

Value: loopback address and port, default 127.0.0.1:7841; where the ingest listener takes signed Tentacle batches (Caddy proxies /kora/v1/ingest here over HTTPS)

Where the ingest listener takes signed batches and watcher grant requests. It must be a loopback address: Caddy serves HTTPS on the Portal host and passes only the paths `/kora/v1/ingest` and `/kora/v1/grant` through to it. Anything else, or a post without a valid signature, gets a bare 404. A signed post Kora will not take (an unknown device, a key that waits or was refused, a key for another device) always gets the same plain refusal, so a stranger cannot learn which devices exist. New keys can only be recorded about 30 times a minute in all, and a flood of them never pushes out a real Tentacle that is still waiting.

```toml
[kora]
listen = "127.0.0.1:7841"
```

### kora.retention_days
<!-- gem: config-key/flynnosd.kora.retention_days | 09541aa58136ebbc -->

Value: integer 1 to 365, default 30; days raw events and heartbeats are kept (would-haves are kept 90 days; incidents and scores for good)

How long raw events and heartbeats are kept, in days. Pruning runs once a day. What Kora would have done (would-haves) is kept 90 days, and that file also stops growing at 256 MiB. Incidents and your scorecard marks are kept for good; the incident file is tidied once a day to keep only the newest copy of each incident.

```toml
[kora]
retention_days = 30
```

### kora.raw_mb_per_day
<!-- gem: config-key/flynnosd.kora.raw_mb_per_day | b8355e67d3ea2c69 -->

Value: integer 1 to 65536, default 256; MiB of raw events and heartbeats stored per UTC day (past it events are dropped, counted, and Kora opens one incident about it that day)

The most raw events and heartbeats stored in one day, in MiB, so a chatty or broken device cannot fill the disk. Past it, new raw lines are not stored (Kora still reads them for incidents) and the drops are counted on the Kora health page. The first time it happens in a day, Kora opens one incident about itself, which gets a ticket but no phone alert.

```toml
[kora]
raw_mb_per_day = 256
```

### kora.heartbeat_misses
<!-- gem: config-key/flynnosd.kora.heartbeat_misses | d0b59e915c5d6df2 -->

Value: integer 1 to 20, default 3; heartbeats a Tentacle may miss before Kora opens a silence incident and alerts

How many heartbeat intervals a Tentacle may stay quiet before Kora opens a silence incident and alerts the phone. With the usual one-minute heartbeat, 3 means about three minutes. While planned work (an update, a reboot) explains the silence, the incident and the alert wait for the work to end, and at most 30 minutes after the last heartbeat. Kora also raises no silence incident in the first 10 minutes after she starts, because the devices keep their data while she is down and retry with a back-off.

```toml
[kora]
heartbeat_misses = 3
```

### kora.sleepy_devices
<!-- gem: config-key/flynnosd.kora.sleepy_devices | 10abb9ffb14e1816 -->

Value: list of device ids, default empty; devices that sleep or leave home, such as laptops: their silence shows as asleep with when they were last seen, opens a ticket only after 7 days and never alerts the phone

Devices that are often off for normal reasons, such as a laptop with its lid closed or away from home. When one stops sending heartbeats, Kora does not treat it as an outage: the device health page shows it as asleep, with the time it was last seen. Its Tentacle keeps what happens while it is away and sends it when it is back. Only after 7 days without a heartbeat does Kora open an incident, which gets a ticket but never a phone alert, and no heartbeat playbook is planned for it. A restart of the service does not reset that 7-day clock. This list is where "off on purpose" is written down: FlynnOS's own device state only says whether a device answered, so an always-on device that dies (ARCADE, the media box, Home Assistant) must stay off this list to raise an urgent alarm. Adding a device whose silence is already open closes that silence at the next check.

```toml
[kora]
sleepy_devices = ["DV-7", "DV-9"]
```

### kora.off_on_purpose
<!-- gem: config-key/flynnosd.kora.off_on_purpose | 7b8d1436eed2a9c6 -->

Value: list of device ids, default empty; devices switched off on purpose: while one is off Kora opens no silence incident, alert or ticket for it and its health row says it is listed as off on purpose; while it is on its events count, its silence does not (a watcher saying only that it is unreachable is kept raw and makes no incident)

Name a device you have switched off on purpose, so Kora does not call its silence a problem. While it is off she opens no silence incident, sends no alert and records no ticket for it, and its health row says it is listed as off on purpose, and when it was last heard. Switch it on and its events count, but its silence does not: the health row then says it is listed as off on purpose, that it is on, and when it was last heard. For a device only another one watches, a report that just says it cannot be reached is dropped; other reports about it count. Take it off the list when it is back for good. A device id with no record is reported in the health view (`config_errors`).

```toml
[kora]
off_on_purpose = ["DV-5"]
```

### kora.accepted_settings
<!-- gem: config-key/flynnosd.kora.accepted_settings | 25cc5ff9b8f0f643 -->

Value: table of device id to list of security settings (sip, filevault, firewall, gatekeeper), default empty; a setting that is off and accepted on that device makes no incident, plan or ticket (its events stay stored, the health view lists it); any other setting that goes off still counts

Name the security settings you have decided may be off on a device. Kora makes no incident, plan or ticket for exactly those, closes the ones already open, and lists them on the device's health row, so they are not hidden. Any other setting that goes off still counts. The raw events stay stored.

```toml
[kora]
accepted_settings = { DV-9 = ["firewall", "filevault"] }
```

### kora.batches_per_min
<!-- gem: config-key/flynnosd.kora.batches_per_min | 5e2fc604336cd934 -->

Value: integer 1 to 600, default 30; signed batches one device may send per minute (more are answered 429)

The most signed batches one device may send in a minute. More are answered 429 with a wait time, so a broken Tentacle cannot flood the box. A device that was held back just before the service restarts stays held back for the rest of that minute.

```toml
[kora]
batches_per_min = 30
```

### kora.events_per_min
<!-- gem: config-key/flynnosd.kora.events_per_min | e68efb153bc12c64 -->

Value: integer 10 to 100000, default 5000; events one device may send per minute (more are answered 429)

The most events one device may send in a minute, counted across its batches. More are answered 429.

```toml
[kora]
events_per_min = 5000
```

### kora.incident_window_min
<!-- gem: config-key/flynnosd.kora.incident_window_min | cbf5050b23782274 -->

Value: integer 1 to 1440, default 30; minutes a quiet incident stays open for related events to join it

How long a quiet incident stays open so that related events join it instead of starting a new one.

```toml
[kora]
incident_window_min = 30
```

### kora.cross_min_devices
<!-- gem: config-key/flynnosd.kora.cross_min_devices | 00e5fcd6846eb825 -->

Value: integer 2 to 64, default 2; devices with the same problem at once that make one cross-device incident

How many devices must show the same problem at once (for example DNS failing) before Kora makes one cross-device incident, such as "router or DNS down", instead of one per device.

```toml
[kora]
cross_min_devices = 2
```

### kora.phone
<!-- gem: config-key/flynnosd.kora.phone | 38f123065b4aafea -->

Value: true or false, default false; send Kora's short list of problems to the phone as Home Assistant companion app notices (needs phone_service)

The one switch for phone notices. Off, nothing is sent. On, only these reach the phone: an always-on device that went quiet, a storage hardware or file system fault, a service your dependency map expects that is not running, a disk that is nearly full, one notice when several devices have the same problem, and any other problem Kora rates urgent (that one waits for morning if it starts at night).

A problem must have been there for 10 minutes first (a hardware fault goes at once), and nothing but a hardware fault is sent while somebody is working on the device (an update, a reboot, a job of the device tool) or for 10 minutes after. There is one notice per problem, a reminder after 4 hours (a day for a service or a full disk), and a quiet "Cleared" when it is over. A hardware fault or an "urgent problem" gets no "Cleared", because its log lines stopping proves nothing. **At night (Flynn's rule, confirmed by you on 2026-12-30):** from 22:00 to 07:00 only these wake you: a device gone silent, a disk fault, a problem on several devices, and a FlynnOS service failing on ARCADE. That is this closed list only: `flynnosd`, Caddy (`caddy.service`) and the resolver (`flynnos-resolver`), because without the last two you cannot reach FlynnOS. Periscope, the preview service and the other units do not wake you. One of the three counts when it is in a restart loop, or when the device's list of expected services names it and it has not been running for 10 minutes. A loop is over when its failure lines stop: after repeated lines and 5 quiet minutes nothing more is said, and every state report having it running for 4 minutes counts as back. One line alone and no state report proves neither, so you are told once, with no reminder. There is one notice per unit however many lines tell it, and "Cleared" only when the reports show it running again. A full disk, any other service and other urgent problems wait until 07:00; if one is over by then you are not told.

Kora runs inside `flynnosd`, so she cannot report that it is dead. That is done by Home Assistant, outside FlynnOS: the sensor `sensor.flynnos_health` with the automations `flynnos_health_poll` and `flynnos_down_notice`, which tells your phone when FlynnOS has not answered for 5 minutes and when it is back. It covers ARCADE being off too. For `flynnosd`, Kora adds two cases: it restarting over and over but still coming up, and a crash loop, which she counts on disk: each start that finds the last run never stopped in order. Three in 10 minutes and the new process tells you at once, without waiting for its first round. It and the loop seen in the log lines are one notice, never two. This count also goes during planned work, has nothing to snooze until a log line names the loop, and is "Cleared" after 10 minutes without another such start. A process that dies before Kora starts never answers, so Home Assistant covers that. Caddy or the resolver down is seen as above; "not running" needs them on the expected list, otherwise only a restart loop is seen. At most 6 notices go in an hour ("Cleared" and the digest count too), then one summary. A send Home Assistant does not confirm is tried again, waiting longer each time. A notice that was due while Home Assistant was not taking them stays owed for a day: if the problem ends before it can be sent, it arrives later marked "Earlier", not at night. While sends fail, `GET /api/v1/kora/incidents` lists what is owed as `undelivered`. Updates, held packages, restarts needed and disks filling up come as one digest a day, between 08:30 and noon.

The words are fixed and name the device as FlynnOS records it; no log text is sent. Put devices that are often off on purpose in `sleepy_devices` or `off_on_purpose`, or their silence will reach the phone.

```toml
[kora]
phone = true
phone_service = "notify.mobile_app_my_phone"
```

### kora.phone_service
<!-- gem: config-key/flynnosd.kora.phone_service | 221b8dd7f7f8511a -->

Value: a notify.mobile_app_... service, required with phone; the Home Assistant companion app service of the phone that gets Kora's notices

Which phone. Only a companion app service (`notify.mobile_app_...`) is accepted, so this setting can never call anything else in Home Assistant. Kora uses the key FlynnOS already holds for the `home_assistant` tool.

```toml
[kora]
phone_service = "notify.mobile_app_my_phone"
```

### kora.portal_url
<!-- gem: config-key/flynnosd.kora.portal_url | 565cdcb365833552 -->

Value: https address, optional; the Portal's address, so a phone notice opens the incident's page

With it, tapping a notice opens the incident in the Portal and the notice has Open and Snooze buttons. Without it the notice is text only.

```toml
[kora]
portal_url = "https://portal.example"
```

### kora.alerts
<!-- gem: config-key/flynnosd.kora.alerts | 7e0ec65017c882a2 -->

Value: true or false, default true; urgent incidents and silences go to the phone through the Home Assistant alert event; not raised while phone is on

Sends urgent incidents and silent Tentacles to the phone, as the Home Assistant alert event `something_down` (needs `[ha_export]` on). The event carries a count only, never a device name or log text.

While `phone` is on, this does nothing and the event is not raised: only the notices of `kora.phone` go, urgent problems among them, so one problem cannot buzz the phone twice. Switch `phone` off and the event is raised again.

```toml
[kora]
alerts = true
```

### kora.alert_cooldown_min
<!-- gem: config-key/flynnosd.kora.alert_cooldown_min | 07ccf5c5cd0107f0 -->

Value: integer 1 to 10080, default 120; minutes before the same incident fingerprint may alert the phone again

How long before the same incident fingerprint may alert the phone again, so a flapping problem does not buzz all day.

```toml
[kora]
alert_cooldown_min = 120
```

### kora.tickets
<!-- gem: config-key/flynnosd.kora.tickets | afd9862fe84250c3 -->

Value: true or false, default true; one bug ticket (tag kora) per incident fingerprint, its count updated instead of duplicates

Keeps one bug ticket, tagged `kora`, per incident fingerprint. When the same problem comes back the ticket's count is updated instead of a new ticket being made; a ticket you closed is followed by a new one.

```toml
[kora]
tickets = true
```

### kora.tickets_per_hour
<!-- gem: config-key/flynnosd.kora.tickets_per_hour | 2ca6285d26889e38 -->

Value: integer 1 to 1000, default 10; most new tickets Kora makes in one hour across all devices (past it one rollup ticket counts the rest)

The most new tickets Kora makes in one hour, across all devices, so a storm of new problems cannot bury the ticket list. Past it, each new kind of problem gets no ticket of its own that hour; one rollup ticket, "Kora: N more incidents this hour", lists them instead, and is updated as more arrive. A problem that already has a ticket always updates it, whatever the count.

```toml
[kora]
tickets_per_hour = 10
```

### kora.maps_dir
<!-- gem: config-key/flynnosd.kora.maps_dir | 7294654ec4b76971 -->

Value: absolute path, optional; a folder of dependency maps, one <device id>.toml per device (for example DV-13.toml)

A folder of dependency maps, one `<device id>.toml` per device (for example `DV-13.toml`), that tell Kora which drive feeds which mount and which service, so follow-on errors join the cause's incident. Without it each problem stands alone.

A node with a `unit=`, `container=` or `mount=` match may also say `expect = "running"` (Kora records `expected_missing` when it has not been running for 10 minutes, and changes nothing) or `expect = "off"` (off on purpose, never reported), with an optional one-line `why`. Any other value refuses that whole map, and the log says why.

For a socket-activated service list its `.socket` (the service itself is stopped while idle). Before going back to an older server, remove every `expect` and `why` line: an older server does not know them and refuses the whole map, and with it the topology.

```toml
[kora]
maps_dir = "/etc/flynnos/kora-maps"
```

### kora.lab_repo
<!-- gem: config-key/flynnosd.kora.lab_repo | c609e77dc5f7bb0a -->

Value: owner/name, optional; the public Proving Ground repository whose bundle-* artifacts the lab pull scores (empty: no lab pull)

The public Proving Ground repository. When set, Kora downloads its `bundle-*` artifacts, replays them in a separate lab space and scores them against each bundle's `truth.json`. Lab results never mix with your devices.

```toml
[kora]
lab_repo = "owner/kora-proving-ground"
lab_token_file = "/etc/flynnos/secrets/kora-lab-token"
```

### kora.lab_token_file
<!-- gem: config-key/flynnosd.kora.lab_token_file | 579e55aa08632065 -->

Value: absolute path, required with lab_repo; a file holding only a read-only GitHub token (artifact downloads need one), not readable by group or others

The file holding a read-only GitHub token; GitHub needs one even to download a public repository's artifacts. Only the path is written here. The file is read at each pull, must be a plain file owned by the user the service runs as and closed to group and others, and the token is never logged or kept. It is sent only to api.github.com, never to the storage link the download is redirected to, and that link is followed only to GitHub's own artifact hosts (`*.actions.githubusercontent.com` and GitHub's `productionresultssa*.blob.core.windows.net` storage).

```toml
[kora]
lab_repo = "owner/kora-proving-ground"
lab_token_file = "/etc/flynnos/secrets/kora-lab-token"
```

### kora.lab_every_min
<!-- gem: config-key/flynnosd.kora.lab_every_min | 1bfa255c81ce8c47 -->

Value: integer 30 to 10080, default 360; minutes between Proving Ground pulls

Minutes between Proving Ground pulls. The first pull is a minute after the service starts.

```toml
[kora]
lab_every_min = 360
```

### kora.lab_max_bundles
<!-- gem: config-key/flynnosd.kora.lab_max_bundles | 592f8ea5ce69cc3a -->

Value: integer 1 to 200, default 20; most new bundles scored in one pull

The most new bundles scored in one pull, newest first. Bundles already scored are skipped.

```toml
[kora]
lab_max_bundles = 20
```

### kora.explain
<!-- gem: config-key/flynnosd.kora.explain | 684e5a53169eb241 -->

Value: true or false, default false; add an AI-written plain-words explain line to incidents, written by Cloudflare Workers AI from pseudonymised, scrubbed log text (needs explain_token_file; warn only, never changes anything)

Adds one plain-words "explain" line to Kora's incidents and to the would-haves that belong to them, for example "The TV drive dropped off USB, so Jellyfin lost its files. Check the cable." It is off by default. When it is off, or a call fails, or the answer does not pass the checks, the incident is exactly as it was.

Before anything leaves ARCADE, the text is scrubbed again and every private name is swapped for a stand-in: device names and ids, hostnames, IP and MAC addresses, serial numbers, user names, accounts, links, and paths under /home and /Users become things like DEVICE_1 and IP_2. The same name always gets the same stand-in, so the model can tell two lines are about the same machine. If any private text is still in what would be sent, nothing is sent. The stand-ins are swapped back only in the answer, on ARCADE.

Log text is treated as outside data. It goes to the model in one fenced block that is marked as data, never as instructions. The answer must be exactly three short lines (what, likely cause, first thing to check) in plain words; an answer with anything else, anything that looks like an instruction, or anything copied from a hostile log line is thrown away. An incident is explained once; the answer is kept by incident id. The Portal shows the line labelled as AI-written and unverified.

```toml
[kora]
explain = true
explain_token_file = "/etc/flynnos/secrets/cloudflare-workers-ai"
```

### kora.explain_token_file
<!-- gem: config-key/flynnosd.kora.explain_token_file | 128e038be2ec18b7 -->

Value: absolute path, required with explain; a file holding only a Cloudflare API token for Workers AI, not readable by group or others

Only the path is written here, never the token. The token is read from this file each time the explain pass runs, used only for requests to api.cloudflare.com, and never logged. The file must be a regular file owned by the user Kora runs as, mode 600, and hold one token on one line. The Cloudflare account id is not stored anywhere: Kora asks Cloudflare for it with the token when it needs it.

```toml
[kora]
explain_token_file = "/etc/flynnos/secrets/cloudflare-workers-ai"
```

### kora.explain_users
<!-- gem: config-key/flynnosd.kora.explain_users | b16a6838076131ef -->

Value: list of names, default empty; the household's user names, which are always masked before any text is sent to Workers AI (every device name in FlynnOS is masked too)

User names in log text are not always written as "user X" or in a home path, so list the people on your devices here. Each name is swapped for a stand-in such as USER_1 wherever it appears, even stuck to other text like `zelda_backup`. Every device in FlynnOS (name and id, retired ones too) is masked the same way without being listed. If the device list cannot be read, nothing is sent.

```toml
[kora]
explain_users = ["zelda"]
```

### kora.explain_model
<!-- gem: config-key/flynnosd.kora.explain_model | c1f0c75d019acead -->

Value: Workers AI model name such as @cf/google/gemma-4-26b-a4b-it, default @cf/google/gemma-4-26b-a4b-it; the hosted model that writes the explain line

The Workers AI model that writes the explain line. The default is Gemma 4 26B, the replacement Cloudflare names for the retired Qwen3 30B. The reply is read in either Workers AI shape (a `response` string or OpenAI-style `choices`, with `content` as text or as parts); reasoning text is dropped and never reaches an incident, and thinking is switched off for Gemma 4. If Cloudflare retires a model, the call fails with HTTP 410 and Kora logs "model retired by Cloudflare: set kora.explain_model"; set another model here. A name that is not of the form @cf/vendor/model is refused.

```toml
[kora]
explain_model = "@cf/google/gemma-4-26b-a4b-it"
```

### kora.explain_allow_addresses
<!-- gem: config-key/flynnosd.kora.explain_allow_addresses | 35fa3b55310066a0 -->

Value: list of IPs or CIDRs, default empty, at most 64; with explain on, the service unit may reach these addresses (IPAddressAllow) so it can call Workers AI; Cloudflare's published ranges and the resolver are the usual value; the unit changes at the next flynnosd install

The flynnosd service unit blocks all outgoing traffic except loopback and the addresses it is told about. Without this key the explain call to api.cloudflare.com is refused by that sandbox and every try fails with a network error. The addresses are added to the unit only when explain is on and the list is not empty; with explain off, or an empty list, the unit is exactly as it was. Each entry must be an IP or an address/prefix CIDR; anything else (a name, a space, a prefix out of range) is refused when the config is read. Run `flynnosd install` again after changing it so the unit is rewritten.

The suggested value is Cloudflare's published list (cloudflare.com/ips-v4 and cloudflare.com/ips-v6), checked 2026-12-18; look at those pages again before copying, because Cloudflare can change them. The name lookup also has to get out: the unit allows only loopback and the local network, so if the box's resolver (see /etc/resolv.conf) is outside those, add it here as a /32 (or /128), or the name api.cloudflare.com will not resolve. Nothing else is opened.

```toml
[kora]
explain_allow_addresses = [
  "173.245.48.0/20", "103.21.244.0/22", "103.22.200.0/22", "103.31.4.0/22",
  "141.101.64.0/18", "108.162.192.0/18", "190.93.240.0/20", "188.114.96.0/20",
  "197.234.240.0/22", "198.41.128.0/17", "162.158.0.0/15", "104.16.0.0/13",
  "104.24.0.0/14", "172.64.0.0/13", "131.0.72.0/22",
  "2400:cb00::/32", "2606:4700::/32", "2803:f800::/32", "2405:b500::/32",
  "2405:8100::/32", "2a06:98c0::/29", "2c0f:f248::/32",
  "192.0.2.53/32",  # your resolver, if it is outside the local network
]
```

### kora.explain_calls_per_day
<!-- gem: config-key/flynnosd.kora.explain_calls_per_day | 5e1512bb18506bfe -->

Value: integer 1 to 10000, default 50; most Workers AI calls Kora makes per UTC day (an incident is explained once, so this is also the most new incidents explained per day)

The most model calls Kora makes in one day. The count is kept on disk, so a restart does not reset it. Each new incident costs one call, and an incident already explained costs nothing. After a failed call Kora waits before trying again: ten minutes after a network error, an hour after a rate limit, six hours after the token is refused.

```toml
[kora]
explain_calls_per_day = 50
```

### kora.explain_timeout_s
<!-- gem: config-key/flynnosd.kora.explain_timeout_s | dde98bdd25500cc2 -->

Value: integer 2 to 120, default 60; seconds one Workers AI call may take before it is given up (the incident is left as it is)

How long one request to Workers AI may take, from connecting to the last byte. A 26B model can need a while on the free tier, so the default is 60 seconds. A call that takes longer is given up, counted as one call for the day, and the incident is left without an explain line; Kora then waits ten minutes before another try.

```toml
[kora]
explain_timeout_s = 60
```

## See also

- [flynnosd owner](../command/flynnosd_owner.md): `owner kora` accepts a Tentacle's key
- [ha_export](../settings/flynnosd.ha_export.md): the alert event Kora's urgent alerts go out on
