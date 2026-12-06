# FlynnOS device access: research and design (draft v2)

Status: **draft for Flynn's review.** This is a design only, with no code. It
covers Flynn's device-access requirements of 2026-12-06 (his words are in the
private design repo's `docs/source/`) and the research behind them. Nothing
here is decided until Flynn answers §13. Claude's suggestions are marked
**Suggestion**.

v2 folds in the independent review of PR #169 (M1–M10 and the should-fixes)
and the external AIs' answers to round 1. Its main change is to be honest
about what software on ARCADE can and can't stop.

Inputs:
- Decisions: F-015 §6 and §8 (owner proof, audit under everything), F-017 (one
  TOML config, secrets by name only), F-019 (names), F-023 (few tools, token
  budget, risk flagged in `plan`), F-029 (FlynnOS on ARCADE), F-030 (remote
  MCP, scopes), F-031 (Claude's `claude` account on ARCADE with full sudo).
- Docs and issues: `docs/design/remote-mcp.md`, `docs/design/kernel.md`,
  issues #71 (SSH for Claude) and #24 (readings pushed by devices).
- Standards: MCP 2026-07-28, MWS, Hardware Write Safety 0.1 (HWS), Anthropic's
  Model Hardware Standard (F-002).

---

## 0. ELI5

- **ARCADE is the front desk.** Claude never talks to a device directly. It
  asks FlynnOS on ARCADE, and FlynnOS opens the right door with keys that only
  ARCADE holds. If ARCADE is off, every door stays shut, provided nothing else
  (such as a direct Home Assistant connector) bypasses ARCADE.
- **Every device has two doors.** The front door is the device's own API or
  MCP server, used for normal work such as building a Home Assistant
  dashboard. The back door is SSH, used for repairs, OS updates and logs.
- **Claude uses ready-made actions first.** Each device plugin ships named
  actions with a preview, run through `plan` then `apply`. Everything is
  logged.
- **The raw shell is a separate tool.** The Claude app asks Flynn about it on
  its own.
- **The honest part.** Claude is root on ARCADE (F-031), so the front desk is
  a *security* boundary against outsiders and mistakes. It is **not** a
  *safety* boundary against Claude. Anything that must hold even against
  Claude has to live somewhere Claude can't change:
  - on the device itself (firmware that checks Flynn's Touch ID signature);
  - on the Mac, in PORTAL with Touch ID;
  - in the wiring.
- **Solar stays read-only.** Keeping Solar Assistant serviceable by shell
  clashes with "never touch the inverters", because that box can write to
  them. §6.2 offers a way through and asks Flynn.
- **SSH keys are 15-minute passes** stamped by ARCADE. A GEM page and a set
  of commands manage every key and password.
- **Conflicts to settle** (§13): F-031 (Claude's full sudo) against "keys
  protected from Claude's sudo"; F-023 (few tools) against the separate
  `shell` tool; servicing Solar Assistant against "never write the
  inverters".

---

## 1. Requirements (Flynn, 2026-12-06)

| # | Requirement |
|---|---|
| D1 | **AI-first.** Claude does the work, with admin-level access where useful (for example, Home Assistant admin: dashboards, adding devices, end-to-end configuration). |
| D2 | **Solar is read-only at the hardware.** Claude may maintain Solar Assistant (updates, config files) but never changes settings on the inverters or charge controllers. SA may be retired, with the two EG4 charge controllers feeding the HA Yellow directly. |
| D3 | **Hub and spoke.** Claude reaches devices only through FlynnOS on ARCADE. All keys and credentials live on ARCADE. |
| D4 | **Two doors per plugin:** the native door (API, MCP or MQTT) and SSH (repairs, OS updates, later a central log server). Each plugin is modular. |
| D5 | **Devices now:** two MacBooks, ARCADE, Home Assistant (HA Yellow, CM4 2 GB, HAOS), Solar Assistant (Pi 5), S.A.W. (CM4, other team, its own `sawbones-mcp`, also needs SSH), the Intel NUC media server. More later. |
| D6 | **Few tools.** A device registry (`get @devices`) with typed ops through `plan`/`apply`. Everything is logged to I/O TOWER. The system fails closed if ARCADE is down. |
| D7 | **Scripts first, full shell second.** The shell is its own MCP tool, so the Claude app's per-tool approval applies (allow once / always, which Flynn can switch to auto). Evaluate MCP elicitation as another approval channel. |
| D8 | **Hardware safety.** Anything that moves something or cuts power needs owner approval for that exact action, limits, and an independent safety layer (HWS). |
| D9 | **SSH CA on ARCADE with short-lived certs.** The CA key and hardware secrets are protected from Claude's sudo. There is a full management toolset and a GEM page to add, remove, edit and rotate keys and passwords. |
| D10 | **Clients.** Any Claude client, local or remote, gets the same read/write device access. Non-Claude clients (for example Grok) are read-only for now. |
| D11 | **Certs last 15 minutes** (Flynn, 13:02; media-server work can take longer than 5). A running SSH session is not cut when its cert expires, because expiry matters only at login. Plugins renew certs without fuss for new connections. |

### 1.1 What each layer can honestly enforce

| Layer | Holds against outsiders and mistakes | Holds against root-Claude on ARCADE |
|---|---|---|
| Risk classes, previews, scopes, never-touch guards, masking (in GRID on ARCADE) | yes | **no**: advisory. Claude-as-root can edit GRID, its config or its stores. They catch mistakes and make every action visible. |
| Device-side checks: sshd cert options, `principals=`, `source-address`, forced commands | yes | partly: they hold until root-Claude can mint any cert it wants (§9.2) |
| Device firmware that checks a FLYNN KEY signature and a device nonce (§8) | yes | **yes**, if Claude can't reflash that firmware |
| PORTAL on the Mac, with a Secure Enclave key that needs Touch ID on every signature | yes | **yes**, if Claude's Mac login can't change PORTAL (§6.4) |
| Wiring: no actuator on a bus that the Claude path can reach, RS-485 TX cut | yes | **yes** |

The classes and gates in GRID are the boundary for ordinary work. For
hardware (D2, D8) and for the CA key (D9), only the last three rows count.

---

## 2. Research

### 2.1 Home Assistant's MCP server (`mcp_server`)

Source: <https://www.home-assistant.io/integrations/mcp_server/> (fetched 2026-12-06).

- **Two built-in tool sets.**
  - "Device control" (Assist) reaches only entities exposed to voice
    assistants.
  - "Home Assistant" is admin-only and reaches everything.

  Other integrations can add sets. The main URL `/api/mcp` serves the chosen
  sets, and each set also has its own URL (for example `/api/mcp/assist`).
- **Options on the main URL:** expose all AI tools (on by default), choose
  sets, require an administrator account (on by default), and read-only (off
  by default, removes tools that change state such as "Call action").
- **Auth:** OAuth 2.0 with PKCE and Client ID Metadata Documents, no dynamic
  registration and no client secret. The page doesn't mention long-lived
  tokens on `/api/mcp` (probe, §12).
- **Transport:** HTTP. Tools, prompts and one resource (Device control only)
  are supported; sampling and notifications are not.
- **Admin scope: yes, but all-or-nothing.** HA has no scoped tokens. The
  author of the community integration `ha-llm-admin-tools` says this
  exposure "cannot be closed down with the current means"
  (<https://community.home-assistant.io/t/llm-admin-tools/1032077>). That
  integration starts read-only, with per-domain write allowlists and dry-run
  previews. It is third-party.
- **Non-admin HA users** can't use admin commands, but they can still call
  any service. A narrower HA user doesn't take an actuator out of reach.
- **ARCADE as an MCP client of HA: yes.** It's Streamable HTTP on the LAN,
  with FlynnOS's own credential (§6).
- **Unofficial alternative:** `ha-mcp` (MIT, 87 tools, admin long-lived
  token, stdio deprecated; <https://github.com/homeassistant-ai/ha-mcp>). Its
  tool list is a checklist for our typed ops, but re-exporting it would break
  F-023's budget.

### 2.2 Home Assistant's MCP client (`mcp`)

Source: <https://www.home-assistant.io/integrations/mcp/>. HA can be an MCP
client for its own conversation agents. It speaks Streamable HTTP, then falls
back to SSE. It has no stdio, uses OAuth through Application Credentials,
supports tools only, and refreshes the list every 30 minutes. It could later
let HA's voice assistant call FlynnOS as a limited client. It is not on the
device path.

### 2.3 HA admin through REST, WebSocket and Supervisor

- **REST** (<https://developers.home-assistant.io/docs/api/rest/>): Bearer
  long-lived token. States, service calls, `check_config`, templates and the
  error log.
- **WebSocket** (<https://developers.home-assistant.io/docs/api/websocket/>):
  `get_states`, `call_service`, `subscribe_events`, `get_config`,
  `validate_config` and the expose-entity commands are documented. The admin
  commands the frontend uses are not documented: registries, `config_entries`
  and config flows, `lovelace/config/save`, and
  `auth/long_lived_access_token`. The plugin pins them per HA version and
  tests them on a real HAOS image.
- **Supervisor**
  (<https://developers.home-assistant.io/docs/api/supervisor/endpoints/>):
  add-on install, update, options, restart and stdin; backups; core update and
  restart; host reboot and shutdown; and Core, Supervisor, host and add-on
  logs. Reached from outside through Core's WebSocket proxy (probe) or the
  `ha` CLI in the SSH add-on.
- **SSH.** The "Terminal & SSH" add-on
  (<https://github.com/home-assistant/addons/blob/master/ssh/DOCS.md>) gives
  a container with `/config` and the `ha` CLI, as `root` by key. It can't act
  as host root. **Honest note:** a shell with `/config` can read HA's
  `secrets.yaml` and `.storage` (auth data, integration credentials). In
  practice, HA's SSH door is the same as full HA admin plus every credential
  HA holds.
- **Host root** is on port 22222, enabled by an `authorized_keys` file on a
  USB stick labelled `CONFIG`. This "is not for end users"
  (<https://developers.home-assistant.io/docs/operating-system/debugging/>).

### 2.4 EG4 charge controllers and Solar Assistant, read-only

- **The EG4 Web Monitor integration** is not read-only: it has switches,
  numbers, selects and firmware-update entities, and no read-only mode
  (<https://community.home-assistant.io/t/integration-eg4-web-monitor-home-assistant-integration/929930>).
  It doesn't fit D2.
- **ESPHome `modbus_controller`** (<https://esphome.io/components/modbus_controller/>):
  only `number`, `switch`, `select` and `output` write, so a sensor-only
  config reads only. Still, ESPHome firmware can be replaced over the air,
  and its native API has actions. §8.3 lists what the bridges must leave out.
- **PythonProtocolGateway** supports EG4 inverters but has no read-only
  switch (<https://github.com/utdrmac/PythonProtocolGateway>). Not
  recommended.
- **The exact EG4 controller model and its Modbus map are unknown** (§12).
- **Solar Assistant MQTT** (<https://solar-assistant.io/help/integration/mqtt>):
  readings are on `solar_assistant/<device>/<metric>/state`. Writes go to
  `.../set` and `.../set_verified`, are **off by default**, and are enabled by
  "Allow setting changes"
  (<https://solar-assistant.io/help/home-assistant/adjust-settings>). SA is
  wired to the inverters and talks to them itself, so anyone with a shell on
  the SA Pi can write to them (§6.2).

### 2.5 MCP elicitation and client approvals

- **MCP 2025-11-25 elicitation**
  (<https://modelcontextprotocol.io/specification/2025-11-25/client/elicitation>):
  - **Form mode:** the data is visible to the client, and it is never used
    for secrets.
  - **URL mode:** a server page, with consent and the full URL shown, and the
    server must check that the person who opens the page is the same user.
- **MCP 2026-07-28** (<https://modelcontextprotocol.io/specification/2026-07-28/changelog>)
  replaces server-sent `elicitation/create` with **Multi Round-Trip
  Requests** (`resultType: "input_required"`, then a retry with
  `inputResponses`). `elicitationId` is removed, and servers keep their own
  `requestState`.
- **Client support is uneven.** Claude Code has elicitation dialogs
  (<https://code.claude.com/docs/en/mcp>). Public issue trackers show gaps in
  the desktop app and Cowork. Probe before relying on it.
- **Per-tool approval in Claude apps** is keyed by tool name. One public bug
  report says the settings reset on upgrade. The server can't see whether a
  prompt was shown.

---

## 3. Shape

```
 Claude (Mac app, Cowork, web, phone, Claude Code) ── stdio over SSH (F-029) / mcp.plotnode.io (F-030)
                     │  tools: brief find get plan apply … + shell (deferred)
                     ▼
 ARCADE ─ GRID (gridd) ─────────────────────────────────────────────── security boundary (not safety) ─┐
 │ flynnos-mcp → TRON (plan/apply, DISC record of every device action)                                │
 │ devices hub (`flynnos-devices`): registry · plugin host · op router · risk gate · masker · approvals │
 │   doors: http/ws (HA) · mcp-client (HA mcp_server, sawbones-mcp) · mqtt (read) · ssh (15-min certs) │
 │ secrets store (GRID's user)      CA signer (hardware-held key, §9.2)                                │
 └──────┬───────────┬───────────────┬───────────────┬───────────────┬─────────────────────────────────┘
        ▼           ▼               ▼               ▼               ▼
   HA Yellow   Solar Assistant   S.A.W. (CM4)    NUC media     MacBooks (Claude = non-admin login)
               (§6.2: no shell)  sawbones-mcp                  PORTAL + FLYNN KEY (Touch ID per use)
                                 + device HWS                         │ signs exact HW actions
   EG4 controllers ◀─ RS-485 bridge: sensor-only, USB-flashed by Flynn, TX cut ─▶ HA     (safety
                                                                                          boundary:
                                                                                          device + Mac
                                                                                          + wiring)
```

- **One hub, many plugins.** The hub is part of GRID (it shares the kernel,
  I/O TOWER and RECOGNIZER). Plugins are crates registered at start.
- **Only the hub holds device credentials** (D3). Claude's Mac login holds no
  key that any device trusts.
- **Fails closed** (D6). With ARCADE or GRID down, no client reaches a
  device, and certs already issued expire within 15 minutes. This holds
  **only if nothing bypasses ARCADE.** HA's own remote access, or an HA MCP
  connector added straight to a Claude account, would open a second path, so
  the design says neither may exist. The log plugin flags any HA login by a
  user other than `flynnos` or Flynn's own. Flynn's break-glass access is
  separate (§9.4).

---

## 4. The plugin model

### 4.1 Manifest (Rust type, registered at start)

```rust
pub struct DevicePlugin {
    pub kind: &'static str,                 // "home-assistant", "solar-assistant", "saw", "linux-host", "macos-host"
    pub doors: &'static [DoorSpec],         // native and ssh
    pub ops: Vec<DeviceOp>,                 // typed ops, see 4.3
    pub scripts: &'static [ScriptSpec],     // shipped scripts run by the forced-command runner over ssh
    pub credentials: &'static [CredSpec],   // names and kinds only
    pub secret_patterns: &'static [Pattern],// device-specific secret shapes for the masker (9.3)
    pub never_touch: &'static [Guard],      // 8.4
    pub classify: fn(&OpCall) -> Risk,      // for proxied tools and generic calls; must default to HW
    pub logs: Option<LogSpec>,              // 10
    pub settings: SettingsType,             // this plugin's typed section of flynnos.toml (F-017 #10)
}
pub struct DeviceOp {
    pub name: &'static str,                 // "ha.dashboard.set"
    pub version: u32,                       // bound into approvals (8.2)
    pub door: Door,
    pub risk: Risk,
    pub scope: Scope,                       // devices:read | devices:write (4.4)
    pub args: Schema,
    pub preview: fn(&Ctx, &Value) -> Result<Preview, Problem>,  // reads only, unless flagged `preview_writes`
    pub run: fn(&Ctx, &Value) -> Result<Outcome, Problem>,
    pub undo: Option<fn(&Ctx, &Snapshot) -> Result<Outcome, Problem>>,
}
```

Rules:
- **Every op has a preview.** A preview that itself changes state (an HA
  config flow, `integration.add`, which starts a flow on HA) is marked
  `preview_writes`, needs `devices:write`, and is classed as the op itself.
- **Every R1 or R2 write saves a snapshot first.** **Undo compares before it
  restores:** it reads the current state, and if that differs from what the
  op wrote, undo is a conflict shown in `plan`, never a silent overwrite.
- **Plugins name credentials; they never hold them.** The hub injects them,
  and results pass the masker before MCP (§9.3).
- **Classification code and guard lists** are under CODEOWNERS with Flynn's
  required review (§8.5).
- **A `linux-host` base plugin** gives every Linux-like device the common SSH
  ops (`os.update.check`, `os.update.apply`, `service.restart`, `disk.usage`,
  `logs.tail`, `reboot`), each as a forced-command script.

### 4.2 Config (F-017, `flynnos.toml`)

```toml
[[device]]
id = "ha"                       # used as @device/ha
plugin = "home-assistant"
asset = "AS-…"                  # optional link to the asset item
[device.native]
url = "http://homeassistant.local:8123"   # LAN only; TLS recommended (§13)
mcp = "/api/mcp"
credential = "ha.admin-token"              # by name only (F-017 #6)
[device.ssh]
host = "homeassistant.local"
port = 22                                   # the SSH add-on (container), not host 22222
[device.hardware]
hw_list = "hw/ha.toml.sig"      # owner-signed list of HW entities and devices (§6.1); never a HA label

[[device]]
id = "solar"
plugin = "solar-assistant"
[device.native]
mqtt = "solar-assistant.local:1883"
credential = "solar.mqtt-ro"
# no [device.ssh] while SA is in service: see §6.2
```

### 4.3 Risk classes

| Class | Means | Examples | Gate (in GRID: advisory against root-Claude, §1.1) |
|---|---|---|---|
| **R0 read** | changes nothing | states, registries, logs, versions | `devices:read`; logged |
| **R1 config** | reversible software config, with a snapshot | dashboards, automations not touching HW (§6.1), helpers, entity names and areas | `devices:write`; `plan`/`apply`; logged with diff; undo |
| **R2 service** | interrupts a service or is hard to reverse | restart, add-on install or update, core or OS update, reboot, integration add or remove, backup restore | `devices:write`; flagged in the preview (F-023 #5); backup first where possible; **rate and volume limits** (for example, 1 reboot per device per 10 minutes, at most N R2 ops per hour, configurable) |
| **R3 secret** | creates, changes or reveals a credential | rotate the HA token, MQTT user | only inside the secrets tools (§9.3); values never returned |
| **SH shell** | any command | `shell` | `devices:shell` plus the client's per-tool approval (§7) |
| **HW hardware** | moves something, cuts power, writes an inverter or controller setting, or touches HW firmware | relays on mains loads, generator start, S.A.W. motion, `update.*` on a protected device | the device itself checks an owner signature (§8). With no such device-side check, the op is **refused**. Solar settings are never offered (D2). |

**Unknown is HW.** Anything a plugin can't classify (an unknown HA domain, a
new proxied tool, a tool whose arguments can't be resolved) is HW. Since HW
needs a device-side check, unknown in practice means refused.

### 4.4 Scope checks before anything runs

`flynnos-auth`'s scopes (§11) are checked **per op type** inside `get`, `plan`
and `apply`, before any preview, door or approval request:
- `@devices` reads and R0 ops need `devices:read`;
- every preview of a write, every `preview_writes` op, every approval request
  and every `apply` of a device op need `devices:write`;
- `shell` needs `devices:shell`.

A read-only client can't trigger a preview that writes, and can't spam Flynn
with approval requests.

---

## 5. Tools and token budget (F-023)

### 5.1 The registry

- `get {"ids":["@devices"]}`: one line per device (doors and health, last
  seen, pending approvals).
- `get {"ids":["@device/ha"]}`: state summary, op groups with counts, open
  problems, asset links.
- `get {"ids":["@device/ha/ops"]}`: op names and one-line hints;
  `.../ops/<op>`: the full schema.
- `find {view:"logs", filter:{source:"device.ha"}}`: device logs.

**Device text is untrusted data.** This covers log lines, HA entity names,
proxied tool text and command output. It is returned inside a marked
data block (`untrusted: device.<id>`) in `get`, `find` and `shell` results,
and is never treated as instructions.

### 5.2 Ops through plan/apply

```json
plan  {"ops":[{"op":"device","device":"ha","action":"ha.dashboard.set",
                "args":{"dashboard":"energy","config":{…}}, "why":"add solar card"}]}
apply {"plan_id":"…","key":"…"}
```

- `plan` checks scope (§4.4) and the arguments, runs the preview, flags the
  risk class and returns a plan id.
- `apply` makes TRON record a **device action** in DISC (intent before,
  outcome after, using mws-engine's journal so a crash shows `Unknown`). It
  then runs the op and returns the receipt. One write runs per device at a
  time (mws holds).
- **No new tools for devices:** `device` is an op type in the existing
  `plan`.
- **Budget growth is counted.** The token-budget CI snapshot (#154) adds
  `shell`'s definition and sample outputs of `@devices`, `@device/<id>` and
  `@device/<id>/ops` for a fake HA with 100 ops, each against a budget, so
  growth in the catalogue shows in CI.

### 5.3 MCP-to-MCP proxying (HA `mcp_server`, `sawbones-mcp`)

ARCADE is an MCP client of each downstream server (rmcp client, Streamable
HTTP, or stdio over SSH for `sawbones-mcp` if served that way).

- **Downstream tools are not re-exported.** They are ops named
  `<device>.mcp.<tool>` in the catalogue.
- **Classification is by tool and arguments.** "Intent" tools such as HA's
  turn on, turn off and set position are classified **per call**: the plugin
  resolves the target (entity, area or device name) against the owner-signed
  HW list (§6.1). If the target is HW, or can't be resolved to concrete
  entities (for example "all lights in the barn"), the call is HW. Tools
  missing from the table are HW.
- **Full-schema pinning.** The hub pins a hash of each tool's name,
  description, input and output schema and annotations. Any change drops the
  tool to HW (unknown) until reclassified under CODEOWNERS (§8.5), and opens
  a ticket.
- **No token passthrough.** The hub uses its own downstream credential.
- **Caching:** `tools/list` is cached by `ttlMs`, and refreshed on a timer and
  on errors (HA's server sends no notifications).
- **HA's MCP server versus typed ops.** **Suggestion:** use the MCP server
  for Device control reads and for clearly classified tools. Use typed ops on
  WebSocket, REST and Supervisor for dashboards, registries, integrations and
  add-ons, which need previews and snapshots.

---

## 6. Plugins for the current devices

### 6.1 Home Assistant (HA Yellow, HAOS)

- **Credential.** A dedicated HA user `flynnos`, admin, with a long-lived
  token stored on ARCADE. ChatGPT suggested a narrower user. A non-admin user
  can still call any service (§2.1), so it narrows the admin APIs but not the
  actuators. **Suggestion:** use admin, because D1 needs dashboards,
  integrations and add-ons, and test token rotation before relying on it
  (§12).
- **The HW list is owner-signed, never a HA label.** `hw/ha.toml` lists HW
  entities, devices, integrations and areas, and is signed by FLYNN KEY. GRID
  refuses to start the HA plugin if the signature fails. Claude can propose
  edits but can't sign them. HA labels are only shown as a hint, because
  anyone with HA admin can change them.
- **HA classification, failing closed:**
  - Physical domains are HW when the target is on the HW list, and also
    whenever a target can't be resolved: `switch`, `light` (on mains relays),
    `cover`, `lock`, `valve`, `fan`, `climate`, `water_heater`, `humidifier`,
    `vacuum`, `lawn_mower`, `siren`, `alarm_control_panel`, `button`,
    `number`, `select`, `input_*` that drive automations listed as HW,
    `media_player` power, and `update.*` on any HW-listed device or
    integration.
  - **Anything that writes or runs a reference to an HW entity is HW:**
    `automation`, `script` and `scene` create or edit when the YAML mentions
    an HW entity, device, area or integration; `automation.trigger`,
    `script.turn_on` and `scene.turn_on` of such an object; and
    `homeassistant.turn_on/off/toggle` with HW targets.
  - **HW by domain, always:** `shell_command.*`, `rest_command.*`,
    `python_script.*`, `pyscript.*`, `hassio.addon_stdin`,
    `hassio.addon_start/stop/restart` of the ESPHome or Modbus add-ons,
    `esphome.*` actions, `modbus.write_*`, `mqtt.publish` (topic not provably
    outside HW devices), and `homeassistant.reload_*` of HW-related config.
  - **Unknown domains are HW.**
- **Native door ops:**
  - **R0:** states, history, logbook, registries, integrations, add-ons,
    backups, versions, `config.check`, repairs.
  - **R1:** dashboards (JSON diff), automations, scripts and scenes not
    touching HW (YAML diff), helpers, entity metadata, areas.
  - **R2:** `integration.add` (`preview_writes`; HW if on the HW list),
    `integration.remove`, add-on install, update, options and restart (not
    the ESPHome or Modbus add-ons, which are HW), `core.update` (backup
    first), `os.update`, `host.reboot`, `backup.restore`.
  - **R3:** `token.rotate`.
- **MCP door:** Device control plus Home Assistant sets, "require admin" on,
  classified per §5.3.
- **SSH door:** the add-on, used for `ha` CLI scripts and repairs. Its shell
  can read every HA credential (§2.3), so HA SSH counts as SH, and nothing
  HW may depend on secrets HA holds (§8.3). Host root on port 22222 stays
  off (§13).
- **Honest limit:** HA admin can switch anything HA controls. So per M1,
  **any actuator that must be HW-safe must not be switchable by the HA admin
  token alone.** It either sits behind device firmware that checks a FLYNN
  KEY signature (§8.2), or is not connected to HA at all. The HW list and
  classes stop mistakes; they don't stop root-Claude.

### 6.2 Solar Assistant (Pi 5), until it's retired: a conflict for Flynn

**The conflict.** D2 says Claude may maintain SA (updates, config files) and
must never write to the inverters or charge controllers. SA is wired to them
and writes to them by design: its local MQTT `set` topics, its serial or
RS-485 links, and its "Allow setting changes" switch. A shell on the SA Pi,
which root on ARCADE can always reach once it has an SSH door, can do any of
those. **D2's two halves can't both hold while SA is in service.**

**Suggestion (asked as Q6):**
- **No SA shell, and no SA shell principal.** The `shell` tool refuses
  `solar`.
- **SSH only through the `solar-ops` principal** with a forced command to a
  fixed runner on the SA Pi that offers only non-writing scripts: version
  info, disk, logs and health. It has no package install, no config writes
  and no `sa.update`, because an update could change how SA talks to the
  inverters. That runner is installed by Flynn and is on the never-touch
  list.
- **MQTT subscribe-only**, with an ACL that denies publishing to `+/+/+/set*`
  (where SA's broker supports ACLs; otherwise rely on "Allow setting changes"
  being off and checked by the log plugin).
- **SA updates and config changes are Flynn's**, done by hand (Claude can
  prepare the steps as a ticket), until SA is retired in favour of the RS-485
  bridges (§8.3).
- The alternative, accepting that Claude may maintain SA with a shell, means
  accepting that nothing on ARCADE stops a write to the inverters. Flynn
  would have to choose that knowingly.

### 6.3 S.A.W. (CM4, other team)

- **Native door:** `sawbones-mcp` (F-027), proxied per §5.3. The S.A.W.
  team's risk table is a floor FlynnOS can only tighten.
- **SSH door:** `saw-ops` (forced command) and `saw-shell`, with the S.A.W.'s
  sshd trusting ARCADE's CA. This needs the team's agreement.
- **No real-time clock.** The S.A.W. may boot with a wrong clock, so certs
  would fail until time syncs. Its sshd should start CA trust only after NTP
  sync (a `time-sync.target` dependency). Until then only Flynn's
  break-glass key works.
- **HW:** motion and power are HW, checked by the S.A.W.'s own firmware and
  its lit physical button (F-015 #6), which is its independent layer.

### 6.4 NUC media server, MacBooks, ARCADE

- **NUC:** `linux-host` plus a media plugin later. Long jobs run detached
  (`systemd-run`), so they never depend on one connection or cert.
- **MacBooks (M6).** Claude's Mac principals (`mac-ops`, `mac-shell`) map to
  a separate **non-admin** macOS account. That account can't modify PORTAL
  (installed in `/Applications` by an admin, code-signed), can't read
  Flynn's keychain, and can't use FLYNN KEY:
  - **FLYNN KEY** is a Secure Enclave P-256 key, created with biometry
    required on every use (current biometry set) and an access group that
    only PORTAL's signed code can use.
  - **Flynn's break-glass SSH key** is also in the Secure Enclave, with Touch
    ID on every use.
- **ARCADE:** a registry device, reached by GRID locally. Claude's `claude`
  login (F-031) stays the maintenance path.

---

## 7. The `shell` tool and approvals

### 7.1 Why a separate tool (the F-023 trade-off)

D7 wants the Claude app's per-tool approval on the shell, and that setting is
keyed by tool name. This conflicts with F-023 #1 and #5 (ops rather than
tools; risk flagged in `plan`). **Suggestion:** a narrow amendment. Add
exactly one tool, `shell`: deferred (not always loaded), about 150 tokens,
annotated `destructiveHint: true, openWorldHint: true`, and counted in the
budget snapshot.

### 7.2 Shape

```
shell {device, command, why, timeout_s?(≤900), cwd?, detach?}
→ {exit, stdout (masked then capped), stderr (masked then capped), cert_serial, log_id}
```

- Non-interactive, no PTY, one command per call. `detach: true` runs under
  `systemd-run` and returns a handle; its output is read via `find`.
- The cert is for the device's `-shell` principal (§9.1). Devices with no
  shell principal (`solar`) are refused.
- **Recording (M8):** DISC stores the command **after masking**, plus the
  SHA-256 of the raw command, so a secret typed into a command never enters
  the permanent ledger. Output goes to I/O TOWER only, masked before it is
  truncated.
- **Never-touch checks on shell commands are advisory** (§8.4). A shell can
  always find another way. They warn, and the log plugin's drift checks catch
  changes afterwards.
- **Approval setting.** **Suggestion:** leave `shell` on "needs approval" in
  the Claude apps rather than "always allow". Flynn can still switch it to
  auto, and the doc records that this removes the only per-command human
  check.
- **Scopes:** `devices:shell`. Claude clients get it; others never do. The
  tool is left out of `tools/list` without it.

### 7.3 Approval channels compared

| Channel | Server can verify a human said yes? | Per exact action? | Fit |
|---|---|---|---|
| Client per-tool approval (allow once / always) | no | no | **`shell`** (D7): consent UX that Flynn controls |
| Elicitation, form mode (MRTR `input_required`) | no | yes | a nicer R2 prompt where supported; never proof |
| Elicitation, URL mode | only as good as the page; a page served by ARCADE can be changed by root-Claude | yes | **only a pointer**: "open PORTAL to review request K7Q-4MD" |
| **PORTAL on the Mac: renders the signed bytes, Touch ID per signature, verified on the device** | **yes** | yes | **HW** (§8.2) |

**Suggestion:**
- `shell`: client per-tool approval.
- HW: PORTAL plus FLYNN KEY, verified by the device.
- R0–R2: no prompt, logged, with undo and rate limits.

---

## 8. Hardware safety (D2, D8, HWS)

### 8.1 Where the real gate is (M1)

Everything on ARCADE (classes, the HW list check, `apply` checking a
signature) is **advisory against root-Claude**, because root can change GRID.
The gate that holds is **on the device**:
- **firmware that verifies a FLYNN KEY signature** over the exact action and
  a nonce the device issued (§8.2), and enforces the signed limits itself;
- or **the actuator is unreachable** from anything Claude holds (not on HA,
  not on a bus ARCADE can reach).

A device with neither gets **no HW ops at all**. Its physical outputs stay
manual or are taken off the Claude path.

### 8.2 The approval: exact bytes, shown on the Mac, checked on the device (M5)

1. Claude makes a `plan` for an HW op. GRID asks the device for a fresh
   **nonce** (single use, short expiry, kept on the device).
2. GRID builds the **canonical payload** with a fixed field order and
   encoding:
   - device id and the device's public key id;
   - op name and op version;
   - the full arguments;
   - the limits (duration, maximum value, maximum repeats, time window);
   - the expiry;
   - the plan id;
   - the device nonce.
3. **PORTAL on the Mac** gets the payload, parses and **renders it itself**
   from those bytes ("Open gate relay 2 for at most 30 s, before 14:05"). It
   never shows a page or text served by ARCADE. Flynn presses Touch ID. The
   Secure Enclave key signs the payload hash, with biometry on every
   signature, and the key can be used only by PORTAL's signed code (§6.4).
4. `apply` sends the payload and signature to the device. **The device**
   checks:
   - the signature, against the owner public key in its firmware;
   - that the device id is its own;
   - that the nonce is one it issued, unused and unexpired, and burns it
     (so replay is stopped on the device);
   - the expiry against its own clock;
   - the limits.

   Only then does it act, and it enforces the limits itself (for example a
   hardware timer that drops the relay).
5. The outcome is recorded in DISC and I/O TOWER.

URL-mode elicitation, a link in the `plan` result, or a PORTAL notification
only **point Flynn to PORTAL**. They never carry the approval.

### 8.3 Solar: never (D2), and the RS-485 bridges (M3)

- Solar settings are not offered as ops.
- §6.2 handles SA until it's retired.
- **The read-only RS-485 bridges** (one per EG4 controller) are part of the
  safety layer, so:
  - **firmware:** ESPHome `sensor`, `text_sensor` and `binary_sensor` only.
    No `ota:`, no `web_server:`, and no native API actions or services (API
    encryption on, `services:` empty), so neither HA nor ARCADE can change
    the bridge over the network;
  - **flashing:** USB only, by Flynn's hand. The YAML and its secrets live
    outside HA's `/config/esphome` (in Flynn's own private repo or Mac), so
    HA's ESPHome add-on can't rebuild or push it;
  - **in HA:** the bridges' devices and `update.*` entities are on the HW
    list and are classed HW, which means never;
  - **wiring:** where practical, the bridge's RS-485 transmit is electrically
    disabled (a receive-only transceiver, or DE/RE tied to receive) or the
    bus is listen-only. Many Modbus controllers only answer when polled, so
    this may need a passive tap of an existing master's traffic. It needs a
    look at the model (§12). ChatGPT suggested this.
  - **verify** read-only firmware by reading the built config and a test on
    the bench before connecting it.

### 8.4 Never-touch guards: advisory or enforced, per item

| Guard | Through typed ops | Through `shell` | Enforced by |
|---|---|---|---|
| SA "Allow setting changes" | refused | no SA shell (§6.2) | no shell principal; the forced runner |
| Device CA trust (`TrustedUserCAKeys`, principals files, `cert-authority` lines) | refused | **advisory** | drift alert; Flynn's break-glass key (outside CA) still works |
| RS-485 bridge firmware | refused (HW) | not reachable (no OTA, USB only) | the device |
| HA HW list | not editable by Claude (signed) | **advisory** on HA itself; the list file is on ARCADE | FLYNN KEY signature checked at start; root-Claude could swap GRID, so see §8.1 |
| PORTAL, FLYNN KEY | not reachable | not reachable (non-admin Mac account) | macOS, the Secure Enclave |

### 8.5 Review gate for guards and classification (CI/rules change)

**Suggestion:** a `CODEOWNERS` entry that requires Flynn's review on the
classification tables, guard lists, HW payload format and device firmware
specs (for example `crates/flynnos-devices/src/classify/`, `guards/`,
`hw/`). This is a **CI/rules change**, which is Flynn's call (Q10). It needs
branch protection to require code-owner review on those paths. With one owner,
that means Flynn approves each such PR.

---

## 9. SSH CA, secrets and the GEM page

### 9.1 SSH certificates (D11, M10)

- An OpenSSH user CA and host CA on ARCADE. Host certs check device host
  keys without trusting on first use.
- **Validity `-V -5m:+15m`.** The 5 minutes back allow for clock skew. The
  S.A.W. has no RTC (§6.3). Expiry is checked only at login, so running
  sessions and detached jobs carry on. The hub signs a fresh cert when fewer
  than 2 minutes remain, before any new connection.
- **Connection reuse:** `ControlPersist` no longer than the cert's remaining
  life, and **`ControlPath` per device and principal**, so a shell-principal
  connection is never reused for ops and the reverse.
- **Cert options, by principal:**

  | Principal | Options |
  |---|---|
  | `<device>-ops` | `force-command=<runner>`, `no-pty`, `no-port-forwarding`, `no-agent-forwarding`, `no-X11-forwarding`, `no-user-rc`, `source-address=<ARCADE>` |
  | `<device>-logs` | the same, with the log exporter as the forced command |
  | `<device>-shell` | `no-pty`, the no-forwarding options, `source-address=<ARCADE>` (no forced command) |

  The key id carries the device, op, plan id and agent, and the serial is
  unique.
- **Device side:**
  - `TrustedUserCAKeys` with an `AuthorizedPrincipalsFile` per account, or,
    where only `authorized_keys` is possible (the HA add-on, probe), a line
    of the form
    `cert-authority,principals="ha-ops,ha-shell" ssh-ed25519 …` that pins
    which principals the CA may use;
  - `source-address` is checked again on the device where the line supports
    `from=`;
  - **Flynn's account is never a CA principal.** His key is a plain
    authorized key (§9.4), so a minted cert can't log in as him.
- **SSH client.** **Suggestion:** drive the system OpenSSH `ssh` and
  `ssh-keygen` from Rust as subprocesses. They are proven, support certs and
  need no crypto crate. The alternative is `russh` with a crypto backend,
  which is a dependency decision.

### 9.2 Where the keys live: the conflict with F-031, stated honestly

F-031 gives Claude full sudo on ARCADE. **No software-only design on the same
box hides a key from root.**

| Option | Against root-Claude on ARCADE | Cost |
|---|---|---|
| A. Narrow Claude's sudo to a command allowlist | weak: many allowed commands can run code as root | changes F-031 |
| B. **CA key in non-exportable hardware** on ARCADE (a security key's PIV slot), used through PKCS#11 | root **can't copy** the key. Root **can use it directly**, without the signer, as a *signing oracle*: it can mint certs for any principal and validity, and the signer's log won't show them. | one hardware key |
| C. **HW approvals signed off-box** by FLYNN KEY on the Mac and checked by the device (§8.2) | root **can't forge** a hardware action | PORTAL plus device firmware |
| D. A touch-required hardware key for the CA | root can't sign without a physical touch | every 15-minute renewal needs a touch, which defeats AI-first |

What limits B's signing oracle:
- devices pin the CA's principals (`principals=`);
- every cert must come from ARCADE (`source-address`);
- Flynn's account is never a CA principal;
- **issuance is logged off-box from the device side:** every device logs each
  cert login (serial, key id, principal), and the log plugin ships those
  lines to a sink that ARCADE's root can't edit (for example an append-only
  log on the NUC or the Mac, written by a separate non-Claude account). A
  serial that the signer never logged shows up as an alert.

Without that off-box sink, the logging can't be guaranteed, and the doc says
so.

**Suggestion: B + C + the off-box login log, and keep F-031.** "Protected from
Claude's sudo" then means:
- the CA key can't be stolen;
- misuse is limited by device-side pins and is visible off-box;
- hardware can't be actuated without Flynn's Touch ID on the device's own
  check.

Device credentials (HA token, MQTT logins) are root-readable on ARCADE. That
is accepted under F-031, and R3 rotation limits the damage.

### 9.3 The secrets store, masking and tools

- **Store:** `/var/lib/flynnos/secrets/`, mode 0700, owned by GRID's user.
  Values are encrypted at rest with a key wrapped by the hardware key (B).
  Like `auth/`, the store is left out of `export` and backups.
  - **Signer unplugged:** no new certs, so the SSH doors close. A running
    GRID keeps the store open in memory. After a restart without the key,
    the store stays sealed and all device doors are closed (fails closed).
  - **Recovery:** the wrapping key's recovery copy is kept offline by Flynn.
    Losing both means re-creating device credentials from the devices
    themselves with Flynn's owner access, which is possible for every device
    here.
- **Masking (M8).** The masker gets:
  - every live secret value;
  - **values rotated out** (kept for masking only, for a set period);
  - each plugin's **device-side secret lists** (for example the keys in HA's
    `secrets.yaml`, which it reads through the native door and never
    returns);
  - **pattern and entropy detectors** (JWT shapes, `fos_*` prefixes, PEM
    blocks, long high-entropy strings).

  It masks **before** truncating, so a secret cut in half by the size cap is
  still caught. It runs on `get`, `find`, `shell`, proxied results and log
  ingest.
- **Values never reach MCP.** Reads return metadata only.
- **CLI:** `flynnos secrets list | show-meta | add | edit | rotate | remove`,
  with values typed with no echo. `flynnos ca status | revoke <serial> |
  trust-bundle <device>`. **`flynnos ca rotate` is owner-only**: local CLI as
  Flynn plus FLYNN KEY, never an MCP op.
- **MCP:** R3 rotation without Claude seeing the value (the hub creates the
  new HA token, tests it, deletes the old one). Claude can't set or read a
  value.
- **The GEM page "Keys and passwords":**
  - a generated reference page plus a form served by GRID on **loopback or
    the LAN only**, never through `mcp.plotnode.io`, so a secret is never
    typed through Cloudflare;
  - it lists metadata, CA status, serials, device trust and expiries;
  - entering or editing a value needs owner proof;
  - every action is a DISC record (metadata only) and an I/O TOWER event.

### 9.4 Break-glass

Flynn's own SSH key to each device lives in the Mac's Secure Enclave with
Touch ID on every use (§6.4). It is a plain authorized key, not a CA
principal, and is out of reach of Claude's Mac account. If ARCADE is lost,
Flynn can still get in, and the system stays closed to Claude.

---

## 10. The central log plugin

- **Pull over SSH first**, with the `-logs` principal and a cursor per
  device: `journalctl -o json --after-cursor` on Linux, `log show --style
  ndjson` on Macs. No new listener on ARCADE.
- **HAOS:** the Supervisor log endpoints (host, Core, Supervisor, add-ons)
  are journal-based and take a cursor (probe), and HA's `system_log` over
  WebSocket.
- **Push** (journal upload or syslog) comes later, only if pull lags. A LAN
  listener is a stage-2 matter (F-007).
- **Handling:** lines are masked on arrival (§9.3) and marked untrusted
  (§5.1). The level floor applies, warn and up persist, and retention is set
  per device.
- **Off-box sink** for device sshd logins (§9.2), written by a non-Claude
  account.
- **Alerts:** never-touch drift (§8.4), unknown cert serials, logins without
  a CA cert other than Flynn's, HA logins by unexpected users (§3), failed
  updates, disk full.

---

## 11. Clients and scopes (D10, F-030)

New scopes, checked per op type (§4.4):
- `devices:read`: registry and R0;
- `devices:write`: R1–R3, previews of writes and approval requests;
- `devices:shell`: `shell`.

HW additionally needs the device-checked FLYNN KEY signature (§8.2).

- **Claude clients** (stdio over SSH, Claude remote, Claude Code) get all
  three. F-030 #4 ships Claude Code's remote login with read-only
  preselected. D10 suggests full device scopes when it is turned on (Q11).
- **Non-Claude clients** get `devices:read` with **narrow logs**: device
  states and health, but not device log lines, `shell` history or proxied
  raw results, which can hold personal or network detail. The config check
  refuses anything more.

---

## 12. Probes before building (Claude can do these)

1. Does HA accept a long-lived token on `/api/mcp`? What is in the admin
   set's `tools/list`?
2. Do the WebSocket admin commands and `supervisor/api` work with the
   `flynnos` token? Can a token be rotated by API end to end?
3. Does the SSH add-on accept `cert-authority,principals=…` lines and
   `from=`?
4. Do the Claude desktop app, Cowork and claude.ai support `input_required`
   (form and URL)?
5. Which EG4 charge controller model is it: is it Modbus RTU, master or
   slave, can the bridge listen only, and where is the register map?
6. Does SA allow SSH with a forced command, and does its broker take ACLs?
7. Do the Supervisor log endpoints take a cursor?

---

## 13. Open questions for Flynn

### Round 1 (external AIs asked)

Grok, Gemini and ChatGPT all said **yes to Q1–Q5**. ChatGPT's overall note:
**"the hub is a security boundary, not a safety boundary"**: physical
authorization and device-level safety must live outside it. This draft is
written around that.

1. **Keys against Claude's sudo (conflicts with F-031).** Keep Claude's full
   sudo, put the SSH CA key in a hardware security key on ARCADE, and log
   every cert login off-box?
   - *Protects:* the key can't be copied; misuse is limited by device-side
     principal pins and `source-address`, and is visible off-box.
   - *Doesn't protect:* root-Claude can still use the key directly to mint
     certs for the pinned principals.
   - **Claude:** yes. **Grok:** yes. **Gemini:** yes. **ChatGPT:** yes, but
     root can use the key as a signing oracle, so limit principals, keep
     validity short, restrict destinations and audit every signing. (All
     four are in §9.1–9.2.)
2. **One extra tool (conflicts with F-023 #1 and #5).** Add a single
   `shell` tool, loaded on demand, so the Claude app asks you per tool?
   - *Protects:* a human prompt before each shell command while it stays on
     "needs approval".
   - *Doesn't protect:* once set to "always allow" there's no per-command
     check, and the server can't see whether you were asked.
   - **Claude:** yes, and keep it on "needs approval". **Grok:** yes.
     **Gemini:** yes. **ChatGPT:** yes.
3. **Hardware approval on the device.** Every hardware action is shown by
   PORTAL on your Mac from the exact signed bytes, approved with Touch ID,
   and checked by the device's own firmware (signature, one-time nonce,
   limits). A device with no such firmware gets no hardware actions.
   - *Protects:* this is the one gate root-Claude can't fake.
   - *Doesn't protect:* devices without that firmware; their outputs stay
     manual or off the Claude path.
   - **Claude:** yes. **Grok:** yes. **Gemini:** yes. **ChatGPT:** yes.
4. **Solar read path.** Read-only RS-485 bridges per controller: sensors
   only, no OTA, web server or actions, flashed by USB by you only, YAML kept
   outside HA, transmit cut in hardware where practical.
   - *Protects:* neither HA nor ARCADE can change a bridge or write to the
     controllers through it.
   - *Doesn't protect:* SA, while it is still connected (Q6).
   - **Claude:** yes. **Grok:** yes. **Gemini:** yes. **ChatGPT:** yes;
     check the firmware is read-only and electrically block TX if
     practical.
5. **HA login.** A dedicated HA admin user for FlynnOS, its token only on
   ARCADE and rotated without Claude seeing it.
   - *Protects:* one known credential that can be revoked and rotated.
   - *Doesn't protect:* HA admin can switch anything HA controls, so
     HW-safe actuators must not be switchable through HA alone (Q3).
   - **Claude:** yes (admin is needed for D1; a non-admin HA user can still
     call any service). **Grok:** yes. **Gemini:** yes. **ChatGPT:** yes,
     but prefer a narrower HA user where possible and test rotation (probe
     2).

### Round 2 (external AIs not asked yet)

6. **Solar Assistant (conflict inside D2).** Until SA is retired: no shell
   on it, only fixed read-only scripts, with updates and config done by your
   hand? The other way is that Claude services SA with a shell, which means
   nothing stops a write to the inverters. **Claude:** yes (no SA shell).
7. Drive the system's own `ssh` and `ssh-keygen` instead of adding a Rust
   SSH library? **Claude:** yes.
8. HAOS host root (port 22222): keep it off, switched on only by your hand
   for a repair? **Claude:** yes.
9. Your own break-glass SSH key on each device, in the Mac's Secure Enclave
   with Touch ID per use, never a CA principal? **Claude:** yes.
10. **CI/rules change:** require your review (CODEOWNERS) on classification,
    guard, HW-payload and firmware-spec files? **Claude:** yes.
11. When Claude Code's remote login is turned on, preselect full device
    access (a small change to F-030 #4)? **Claude:** yes.

Also needed, not yes/no:
- the S.A.W. team's agreement (CA trust, `saw-*` principals, NTP before
  sshd, owning their risk table);
- the EG4 model (probe 5);
- TLS for HA on the LAN;
- where the off-box login sink lives (the NUC or the Mac).

---

## 14. Build order (after approval)

1. `flynnos-devices` hub:
   - registry and `@devices` reads;
   - plugin trait, risk classes, per-op scope checks (§4.4);
   - untrusted-data marking;
   - the masker (before truncation, rotated-out values, detectors);
   - a fake device for tests.
2. `device` op type in `plan`/`apply` through TRON, the DISC record kind
   (masked commands plus hashes), holds, R2 rate limits, and the budget
   snapshot update.
3. Secrets store with sealing, recovery and signer-unplugged behaviour, the
   CLI and GEM page (loopback or LAN only), then the CA signer, cert options
   and principal pins, cert cache and renewal, `ControlPath` per principal,
   and the `linux-host` plugin.
4. The off-box sshd login sink and the unknown-serial alert.
5. The `shell` tool and `devices:*` scopes.
6. The HA plugin: classification failing closed, owner-signed HW list,
   native, MCP proxy with full-schema pins, SSH. Then SA with no shell,
   forced runner and subscribe-only. Then the S.A.W. proxy, NUC and Macs
   (non-admin account).
7. PORTAL's HW approval screen with the Secure Enclave key, the canonical
   payload format with test vectors, and a reference device-side verifier
   (Rust, `no_std`-friendly, with nonce store). Then the RS-485 bridge
   reference config (sensor-only) and its bench test.
8. The log plugin (SSH pull, Supervisor logs with cursor, narrow logs for
   non-Claude clients) and drift alerts. CODEOWNERS if Flynn says yes to Q10.

Each step is its own PR, green before the next.
