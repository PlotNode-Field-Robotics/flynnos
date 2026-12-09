# FlynnOS plugins and "Up" (what a plugin is, how health is shown)

Status: **design, from F-046** (decisions PR #266; Flynn's words 2026-12-07 11:54
and 12:01). Tracker: GH #225, Sea FT-64. The device hub this builds on is
`docs/design/devices.md`; this page does not change it, it says in plain words
what a plugin *is* and how its health is read.

## ELI5

- A **plugin** is a doorway to one thing (Home Assistant, a charge controller
  gateway, a Mac). FlynnOS holds the key, Claude never sees it.
- Every thing that has an address gets the **same check**, plugin or not: "is it
  Up?" The answer is one word and, when it is not good, a reason.
- The check goes from cheapest to most real, and the **worst problem is the one
  you see**.

## 1. What a plugin is (F-046.1)

A FlynnOS plugin is six things at once:

1. **A key-holding doorway.** The keys and tokens stay on ARCADE in the secrets
   store; the plugin asks for them by name when it makes a call. Claude and Grok
   only ever ask FlynnOS, never the device.
2. **A map of the thing.** The devices, entities, add-ons and settings it has,
   kept current, so a client can look before it acts.
3. **Rules.** Each op is *free*, *needs Flynn's OK* (anything that touches the
   EG4s), or *never*. These are the risk classes of `devices.md` section 4.3.
4. **A record.** Every call, with its arguments and result, goes into the
   FlynnOS ledger.
5. **One shape.** All devices look the same to Claude and Grok: `get @devices`,
   `get @device/<id>`, typed ops through `plan` and `apply`.
6. **GEM pages and asset links.** Each plugin, op and config key has a page, and
   the thing it talks to is an asset, so "last seen" lives on the asset.

In code: the `DevicePlugin` trait in `crates/flynnos-devices` (doors, typed ops,
risks, credential names). The health checks below are four more methods on it,
all with plain defaults, so a plugin that does nothing special still gets a
reachability check.

## 2. The health model (F-046.2 to .5)

One status per plugin or device. Four levels, checked in this order, and the
first one that fails decides what you see:

| level | question | who answers |
|---|---|---|
| **reachable** | does it answer on its port? | FlynnOS (a TCP connect; the time it took is the latency). ICMP ping is not used: it needs raw sockets or root, and a port that answers is the better proof. |
| **logged in** | does the key still work? | the plugin (`check_auth`) |
| **doing its job** | can it make one small real read? | the plugin (`check_read`) |
| **data fresh** | is the last good reading recent enough? | the plugin (`last_good_age_ms`) against the target's `stale_after_s` (EG4 numbers unchanged for 10 minutes is stale) |

A plugin may skip a level it does not have. A plain networked device (a Mac, the
NUC, the Solar Pi, PiKVM) has only the first.

### The words

| word | meaning |
|---|---|
| **Up** | every level that applies passed |
| **Down (why)** | not reachable, or a real read failed; the line says why ("connection refused", "timed out") |
| **Key failed** | reachable, but the key was refused |
| **Stale** | works, but the data is too old |
| **Updating** | the plugin says the device is being updated or restarted on purpose; shown as such, never as broken (but see the 30-minute limit below) |
| **Off** | the target is configured but switched off (`enabled = false`) |

Worst first means: Down, then Key failed, then Stale, then Updating, then Up,
then Off, and within a state the important targets come first.

### When, and how often (F-046.5)

- Every **`[up] interval_s`** seconds (default 30; 30 to 60 is the useful range).
- A failure is **confirmed once** after a few seconds before the state changes,
  so one lost packet does not flip a light.
- While something is **down, checks back off** (doubling, up to
  `[up] backoff_max_s`, default 5 minutes), and drop back to normal when it
  returns.

### What is kept

- The **latest** result of every target (for the list and for `get @health`).
- **Transitions** (Up to Down and so on) go in the ledger as a text reading on
  the target's asset; a probe that changes nothing is not recorded. A target
  that flaps gets at most one such reading every 5 minutes (a Down to Up after
  an alert is always recorded, and where a flap settled is written once the 5
  minutes are over); every change still goes in the daemon log.
- Each asset gets a **last seen** time: the last moment a check passed.
- **Important** targets (the EG4s, Home Assistant) that stay bad for longer than
  `down_alert_s` (default 5 minutes) put a question in **waiting on Flynn**. It
  closes by itself when the target is Up again (or is updating). **Updating for
  more than 30 minutes** counts as down for this alert only: the line still says
  Updating, but an important target then puts the question in waiting on Flynn.
  A phone push through ntfy comes later.

### Where it shows

- **PORTAL, System panel, left, under the status section:** one line each,
  `● HA Yellow · Up · 18 ms · just now`. A failure line says why. A capital
  letter opens details (version, last change, the `get @health/<id>` that reads
  the same). The list shows up to 16 lines, but only the first 8 have a letter.
- **MCP:** `get @health` lists every target with its state, latency, last seen
  and last change, so Claude and Grok see the same thing Flynn does.

## 3. Config

Plugin devices stay in `[[device]]` (`devices.md` section 4.2). What gets
checked is `[[target]]`; a target names a host and port, and optionally the
`device` whose plugin supplies the deeper checks:

```toml
[up]
interval_s = 30
backoff_max_s = 300

[[target]]
id = "ha"
name = "HA Yellow"
host = "homeassistant.local"
port = 8123
device = "ha"          # a [[device]] id: its plugin answers logged in / read / fresh
important = true
stale_after_s = 600
enabled = true
```

FlynnOS ships example targets for ARCADE, the Home Assistant Yellow, the Macs,
the NUC, the Solar Pi and PiKVM, all **off**; a `[[target]]` with the same id
replaces one.

## 4. Not in this design

- The Home Assistant plugin itself (F-045): it implements the checks, it is not
  part of them.
- ICMP, SNMP and push (ntfy) alerts: later.
