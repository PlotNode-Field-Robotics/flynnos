# FlynnOS device access: research and design (draft v1)

Status: **draft for Flynn's review.** It is a design only, with no code. It
covers Flynn's device-access requirements of 2026-12-06 (his words are in the
private design repo's `docs/source/`) and the research behind them. Nothing
here is decided until Flynn answers §13. Claude's suggestions are marked
**Suggestion**.

Inputs: F-015 §6 and §8 (owner proof, audit under everything), F-017 (one TOML
config, secrets by name only), F-019 (names), F-023 (few tools, token budget,
risk flagged in `plan`), F-029 (FlynnOS on ARCADE), F-030 (remote MCP and
scopes), F-031 (Claude's `claude` account on ARCADE with full sudo),
`docs/design/remote-mcp.md`, `docs/design/kernel.md`, issues #71 (SSH for
Claude) and #24 (readings pushed by devices). Standards: MCP 2026-07-28, MWS,
Hardware Write Safety 0.1 (HWS) and Anthropic's Model Hardware Standard (F-002).

---

## 0. ELI5

- **ARCADE is the front desk.** Claude never talks to a device directly. It
  asks FlynnOS on ARCADE, and FlynnOS opens the right door with keys that
  only ARCADE holds. If ARCADE is off, every door stays shut.
- **Every device has two doors.** The front door is the device's own API or
  MCP server, used for normal work such as building a Home Assistant
  dashboard. The back door is SSH, used for repairs, OS updates and collecting
  logs.
- **Claude uses ready-made tools first.** Each device plugin ships named
  actions such as "update Solar Assistant" or "add this dashboard". They go
  through the usual preview-then-do (`plan` then `apply`), and everything is
  logged in I/O TOWER.
- **The raw shell is a separate tool.** Typing any command on a device goes
  through a tool called `shell`. The Claude app asks Flynn "allow once /
  always" for that tool on its own, and he can switch it to automatic.
- **Hardware is different.** Anything that moves something or cuts power
  needs Flynn's own approval for that exact action, set limits, and a safety
  layer on the device that Claude can't change. The solar charge controllers
  are read-only, always.
- **SSH keys are temporary passes.** ARCADE stamps a pass that lasts
  15 minutes. Devices trust the stamp, not a pile of keys. A GEM page and a
  set of commands manage every key and password.
- **Conflicts to settle** (§13): Claude's full sudo on ARCADE (F-031) against
  "keys protected from Claude's sudo", and the separate `shell` tool against
  F-023's "no new tools, risk is flagged in `plan`".

---

## 1. Requirements (Flynn, 2026-12-06)

| # | Requirement |
|---|---|
| D1 | **AI-first.** Claude does the work. It gets admin-level access where useful (for example, Home Assistant admin: dashboards, adding devices, end-to-end configuration). |
| D2 | **Solar is read-only at the hardware.** Claude may maintain Solar Assistant (updates, config files) but never changes settings on the inverters or charge controllers. Solar Assistant may be retired, with the two EG4 charge controllers feeding the HA Yellow directly. |
| D3 | **Hub and spoke.** Claude reaches devices only through FlynnOS on ARCADE. All keys and credentials live on ARCADE. |
| D4 | **Two doors per plugin:** the native door (API, MCP or MQTT) and SSH (repairs, OS updates, later a central log server). Each plugin is modular. |
| D5 | **Devices now:** two MacBooks, ARCADE, Home Assistant (HA Yellow, CM4 2 GB, HAOS), Solar Assistant (Pi 5), S.A.W. (CM4, other team, its own `sawbones-mcp`, also needs SSH), the Intel NUC media server. More later. |
| D6 | **Few tools.** Devices are a registry (`get @devices`), with typed ops through `plan`/`apply`. Everything is logged to I/O TOWER. The system **fails closed** if ARCADE is down. |
| D7 | **Scripts first, full shell second.** The shell is its own MCP tool, so the Claude app's per-tool approval applies (allow once / always, which Flynn can switch to auto). Evaluate MCP elicitation as another approval channel. |
| D8 | **Hardware safety.** Anything that moves something or cuts power needs owner approval for that exact action, limits, and an independent safety layer (HWS). |
| D9 | **SSH CA on ARCADE with short-lived certs.** The CA key and hardware secrets are protected from Claude's sudo. There is a full management toolset and a GEM page to add, remove, edit and rotate keys and passwords. |
| D10 | **Clients.** Any Claude client, local or remote, gets the same read/write device access. Non-Claude clients (for example Grok) are read-only for now. |
| D11 | **Certs last 15 minutes** (Flynn, 13:02; media-server work can take longer than 5). An SSH session already running is not cut when its cert expires, because expiry is checked only at login. Plugins renew certs without fuss for new connections. |

---

## 2. Research

### 2.1 Home Assistant's MCP server (`mcp_server`)

Source: <https://www.home-assistant.io/integrations/mcp_server/> (fetched 2026-12-06).

- **Two built-in tool sets.** "Device control" (Assist) reaches only the
  entities exposed to voice assistants. "Home Assistant" is admin-only and
  reaches everything. Other integrations can add sets. The main URL `/api/mcp`
  serves the chosen sets, and each set also has its own URL (for example
  `/api/mcp/assist` for Device control).
- **Options on the main URL:** expose all AI tools (on by default), choose
  sets, **require an administrator account** (on by default), and
  **read-only** (off by default), which removes tools that change state such
  as "Call action". Any URL that includes the Home Assistant set always
  requires admin.
- **Auth:** "OAuth 2.0 with PKCE", Client ID Metadata Documents (no RFC 7591
  dynamic registration), and no client secret. The page doesn't mention
  long-lived access tokens on `/api/mcp`. HA's HTTP layer accepts them as a
  Bearer on `/api/*`, but this needs a probe (§12).
- **Transport:** HTTP (Claude Code connects with `--transport http`).
  Supported: tools, prompts, and one resource
  (`homeassistant://assist/context-snapshot`, Device control only). Not
  supported: sampling and notifications.
- **Admin scope: yes.** The Home Assistant set with an admin user is the
  admin-level door D1 asks for. **Limit:** HA tokens are all-or-nothing. An
  admin token can do anything an admin can, and HA has no scoped tokens. The
  author of the community integration `ha-llm-admin-tools` says this exposure
  "cannot be closed down with the current means"
  (<https://community.home-assistant.io/t/llm-admin-tools/1032077>). That
  integration adds an admin API that starts read-only, with per-domain write
  allowlists, dry-run previews and a change log. It is third-party.
- **ARCADE as an MCP client of HA: yes.** It's ordinary Streamable HTTP on the
  LAN. FlynnOS's `rmcp` client connects with its own credential (§6). HA's
  own docs say cloud-hosted AI apps need internet access to the instance. We
  avoid that because only ARCADE connects, over the LAN.
- **Unofficial alternative:** `ha-mcp` (MIT, 87 tools covering dashboards,
  automations, config entries, add-ons ("apps"), backups and the device
  registry). It uses an admin long-lived token, and its stdio mode is
  deprecated (<https://github.com/homeassistant-ai/ha-mcp>). Its tool list is
  a useful checklist for our typed ops, but 87 tools re-exported would break
  F-023's budget (§5.3).

### 2.2 Home Assistant's MCP client (`mcp`)

Source: <https://www.home-assistant.io/integrations/mcp/>. HA can be an MCP
*client*: it gives an external server's tools to HA's own conversation agents.
It tries Streamable HTTP, then falls back to SSE. It can't start stdio servers
(it needs `mcp-proxy`). It uses OAuth through Application Credentials,
supports tools only, and refreshes the tool list every 30 minutes. **Use for
us:** later, HA's voice assistant could call FlynnOS (for example "add a
ticket") through `mcp.plotnode.io` as a read-only or limited client (D10). This
is not part of the device path.

### 2.3 HA admin through REST, WebSocket and Supervisor

- **REST** (<https://developers.home-assistant.io/docs/api/rest/>) uses a
  Bearer long-lived token. It covers states, service calls (with
  `return_response`), `POST /api/config/core/check_config`, templates and the
  error log.
- **WebSocket** (<https://developers.home-assistant.io/docs/api/websocket/>)
  authenticates with `access_token`. The documented commands include
  `get_states`, `call_service`, `subscribe_events`, `get_config`,
  `validate_config`, the expose-entity commands and
  `config/entity_registry/list_for_display`. The admin commands the HA
  frontend itself uses aren't on that page: `config/device_registry/*`,
  `config/entity_registry/*`, `config_entries/*` and config flows,
  `lovelace/config` and `lovelace/config/save`, and
  `auth/long_lived_access_token`. They are stable in practice but
  undocumented, so the HA plugin pins them per HA version and tests them
  against a real HAOS image (§12).
- **Supervisor** (<https://developers.home-assistant.io/docs/api/supervisor/endpoints/>)
  takes a Bearer `SUPERVISOR_TOKEN`, which is given to add-ons and Core, with
  `hassio_role` values default, homeassistant, manager and admin. Endpoints:
  add-on install and update (now under `/store/addons/<app>/...`), options and
  restart; backups (new full or partial, restore, download, delete); `POST
  /core/update` (with `backup`); and host reboot and shutdown. From outside,
  an admin reaches it through Core's WebSocket proxy (the frontend's
  `supervisor/api` command; needs a probe) or the `ha` CLI in the SSH add-on.
- **SSH.** The official "Terminal & SSH" add-on
  (<https://github.com/home-assistant/addons/blob/master/ssh/DOCS.md>) puts
  you **in the add-on's container**, with `/config` and the `ha` CLI. Login is
  as `root` by key (`authorized_keys` list), and password login is "NOT
  recommended". It can't install packages or act as host root. **Host root**
  is port 22222, enabled by putting `authorized_keys` on a USB stick labelled
  `CONFIG` and running `ha os import`. This "is not for end users"
  (<https://developers.home-assistant.io/docs/operating-system/debugging/>).
  **Suggestion:** use the add-on SSH as HA's SSH door, and keep host root off
  except for an owner-enabled repair (§13 Q8).

### 2.4 EG4 charge controllers and Solar Assistant, read-only

- **The EG4 Web Monitor integration** covers EG4 inverters, GridBOSS and
  batteries. It doesn't list charge controllers. It is **not read-only**: it
  exposes switches, numbers, selects and firmware-update entities, warns that
  "control entities write settings to your inverter", and documents no
  read-only mode
  (<https://community.home-assistant.io/t/integration-eg4-web-monitor-home-assistant-integration/929930>).
  It doesn't fit D2.
- **ESPHome `modbus_controller`** (<https://esphome.io/components/modbus_controller/>):
  writes come only from `number`, `switch`, `select` and `output` entities.
  A config with only `sensor`, `text_sensor` and `binary_sensor` entries can
  only read. **Suggestion:** an ESP32 RS-485 bridge per charge controller,
  running sensor-only firmware, is the read-only path. The firmware itself
  becomes part of the safety layer (§8).
- **PythonProtocolGateway** (Modbus to MQTT) supports EG4 inverters
  (`eg4_v58`), but it has no read-only switch and doesn't mention charge
  controllers (<https://github.com/utdrmac/PythonProtocolGateway>). Not
  recommended.
- **The exact EG4 controller model and its Modbus map are unknown** (§13 Q6).
- **Solar Assistant MQTT** (<https://solar-assistant.io/help/integration/mqtt>):
  readings are on `solar_assistant/<device>/<metric>/state` (local broker,
  port 1883). Writes go to `.../set` and `.../set_verified`, and are **off by
  default**, enabled by "Allow setting changes" under Configuration → MQTT
  Broker (<https://solar-assistant.io/help/home-assistant/adjust-settings>).
  **Suggestion:** that toggle is on the never-touch list (§8.3). The plugin
  subscribes to `state` only, and the ACL for ARCADE's MQTT credential denies
  publishing to `+/+/+/set*`.

### 2.5 MCP elicitation and client approvals

- **MCP 2025-11-25 elicitation**
  (<https://modelcontextprotocol.io/specification/2025-11-25/client/elicitation>)
  has two modes:
  - **Form mode:** the data is visible to the client. Servers MUST NOT ask
    for secrets this way.
  - **URL mode:** the user is sent to a server page, and the data never
    passes through the client. The client MUST show the full URL and get
    consent, and the server MUST check that the person who opens the page is
    the same user.
- **MCP 2026-07-28** (<https://modelcontextprotocol.io/specification/2026-07-28/changelog>)
  replaces server-sent `elicitation/create` with **Multi Round-Trip Requests**.
  A tool returns `resultType: "input_required"` with `inputRequests`, and the
  client retries with `inputResponses`. `elicitationId` and the completion
  notification are removed, and servers keep their own `requestState`. This
  fits FlynnOS's stateless server (remote-mcp.md threat 9).
- **Client support is uneven.** Claude Code has elicitation dialogs and hooks
  (<https://code.claude.com/docs/en/mcp>). Public issue trackers show feature
  requests and bugs for elicitation in the Claude desktop app and Cowork
  (capability declared, requests auto-declined). Support on the desktop app
  and claude.ai has to be probed before we rely on it.
- **Per-tool approval in Claude apps.** Connector tools have per-tool
  settings (allow always, needs approval, blocked). The setting is keyed by
  **tool name**, so only a separate tool gets its own prompt (D7). One public
  bug report says these settings reset on desktop upgrades. The server can't
  see whether a prompt was shown, so this is consent UX, not a check the
  server can verify.

---

## 3. Shape

```
 Claude (Mac app, Cowork, web, phone, Claude Code) ── stdio over SSH (F-029) / mcp.plotnode.io (F-030)
                     │  tools: brief find get plan apply … + shell (deferred)
                     ▼
 ARCADE ─ GRID (gridd) ──────────────────────────────────────────────────────────────┐
 │ flynnos-mcp → TRON (plan/apply, DISC record of every device action)              │
 │ devices hub (new crate `flynnos-devices`):                                       │
 │   registry  · plugin host · op router · risk gate · approvals · I/O TOWER sink    │
 │   doors:  http/ws (HA)  · mcp-client (HA mcp_server, sawbones-mcp) · mqtt (read) │
 │           ssh (OpenSSH client + CA-signed 15-min certs)                          │
 │ secrets store (GRID's user, 0700)    CA signer (hardware-held key, §9)           │
 └───────┬────────────┬─────────────┬──────────────┬──────────────┬─────────────────┘
         ▼            ▼             ▼              ▼              ▼
   HA Yellow     Solar Assistant  S.A.W. (CM4)  NUC media      MacBooks / ARCADE
   API·MCP·SSH   MQTT(ro)·SSH     sawbones-mcp  SSH            SSH
                                  ·SSH
   EG4 charge controllers ◀── RS-485 read-only bridge (sensor-only firmware) ──▶ HA
```

- **One hub, many plugins.** The hub is part of GRID, so it shares the kernel,
  I/O TOWER and RECOGNIZER. Each device type is a plugin crate registered at
  start (kernel.md §2.4). Nothing is loaded while running.
- **The hub is the only holder of device credentials** (D3). Claude's clients
  hold none. The Mac's Claude has no SSH key that a device trusts.
- **Fails closed** (D6). If ARCADE or GRID is down, no client can reach a
  device: there are no credentials elsewhere, and certs already issued expire
  within 15 minutes. Flynn's own break-glass access is separate (§9.4).

---

## 4. The plugin model

### 4.1 Manifest (Rust type, registered at start)

```rust
pub struct DevicePlugin {
    pub kind: &'static str,                 // "home-assistant", "solar-assistant", "saw", "linux-host", "macos-host"
    pub doors: &'static [DoorSpec],         // native and ssh
    pub ops: Vec<DeviceOp>,                 // typed ops, see 4.2
    pub scripts: &'static [ScriptSpec],     // shipped scripts run over the ssh door
    pub credentials: &'static [CredSpec],   // names and kinds only (token, password, mqtt-user, ssh-principal)
    pub never_touch: &'static [Guard],      // settings no op may change (8.3)
    pub logs: Option<LogSpec>,              // how the log plugin collects (10)
    pub settings: SettingsType,             // this plugin's typed section of flynnos.toml (F-017 #10)
}
pub struct DoorSpec { pub kind: Door /* Http | Ws | Mcp | Mqtt | Ssh */, pub required: bool }
pub struct DeviceOp {
    pub name: &'static str,                 // "ha.dashboard.set"
    pub door: Door,
    pub risk: Risk,                         // 4.3
    pub args: Schema,                       // JSON Schema, served on demand (5.2)
    pub preview: fn(&Ctx, &Value) -> Result<Preview, Problem>, // diff or plan text; reads only
    pub run: fn(&Ctx, &Value) -> Result<Outcome, Problem>,
    pub undo: Option<fn(&Ctx, &Snapshot) -> Result<Outcome, Problem>>,
}
```

Rules:
- **Every op has a preview.** `plan` shows the preview, and `apply` runs it.
  An op without a preview can't register.
- **Every write saves a snapshot first.** Before an R1 or R2 write, `run`
  reads the current state (dashboard JSON, automation YAML, add-on options,
  config file) and stores it as a blob, so `undo` exists wherever the device
  allows it.
- **Plugins never hold secrets.** They name a credential, and the hub injects
  it into the door at call time. Op results pass through I/O TOWER's masker
  before reaching MCP.
- **Each plugin must work over SSH as well** (D4). A `linux-host` base plugin
  gives every Linux-like device the common SSH ops: `os.update.check`,
  `os.update.apply`, `service.restart`, `disk.usage`, `logs.tail` and
  `reboot`. Device plugins build on it.

### 4.2 Config (F-017, `flynnos.toml`)

```toml
[[device]]
id = "ha"                       # used as @device/ha
plugin = "home-assistant"
name = "Home Assistant"
asset = "AS-…"                  # optional link to the asset item (tickets.md assets)
[device.native]
url = "http://homeassistant.local:8123"   # LAN only; TLS recommended (§13)
mcp = "/api/mcp"                           # the set URL used, see §6.1
credential = "ha.admin-token"              # by name only (F-017 #6)
[device.ssh]
host = "homeassistant.local"
port = 22                                   # the SSH add-on (container), not host 22222
principal = "ha-ops"
[device.hardware]
protected_entities = { integrations = ["eg4_*", "modbus", "esphome:solar-bridge-*"], labels = ["flynnos-hws"] }

[[device]]
id = "solar"
plugin = "solar-assistant"
[device.native]
mqtt = "solar-assistant.local:1883"
credential = "solar.mqtt-ro"
[device.ssh]
host = "solar-assistant.local"
principal = "solar-ops"
```

### 4.3 Risk classes

| Class | Means | Examples | Gate |
|---|---|---|---|
| **R0 read** | changes nothing | states, registry lists, logs, versions | none; logged |
| **R1 config** | reversible change to software config, with a snapshot | dashboards, automations, scripts, helpers, entity names and areas, SA config files | `plan`/`apply`; logged with diff; undo |
| **R2 service** | interrupts a service or is hard to reverse | restart, add-on install or update, core or OS update, reboot, integration add or remove, backup restore | `plan`/`apply`; the preview flags it (F-023 #5); a backup first where the device has one |
| **R3 secret** | creates, changes or reveals a credential | rotate the HA token, new MQTT user, CA rotation | runs only inside the secrets tools (§9); values are never returned to MCP |
| **SH shell** | any command | the `shell` tool | the client's per-tool approval (§7) |
| **HW hardware** | moves something, cuts power, or changes an inverter or charge controller setting | relays on mains loads, generator start, S.A.W. motion, any `set` on solar gear | owner signature for the exact action, plus limits, plus an independent safety layer (§8). Solar settings are refused outright (D2). |

**Unknown is HW.** A proxied tool (§5) or an HA service call whose class
isn't known is treated as HW until a plugin rule classifies it, so the
default fails closed.

---

## 5. Tools and token budget (F-023)

### 5.1 The registry

- `get {"ids":["@devices"]}` lists the devices. Each entry is about a line:
  id, kind, doors and their health, last seen, cert principal, and pending
  approvals.
- `get {"ids":["@device/ha"]}` gives one device's state summary, its op
  groups with counts, its open problems and its links to assets.
- `get {"ids":["@device/ha/ops"]}` gives the op catalogue as names and
  one-line hints, grouped. `get {"ids":["@device/ha/ops/ha.dashboard.set"]}`
  gives the full argument schema and an example.
- `find {view:"logs", filter:{source:"device.ha"}}` gives the device's logs
  (I/O TOWER, §10).

### 5.2 Ops through plan/apply

```json
plan  {"ops":[{"op":"device","device":"ha","action":"ha.dashboard.set",
                "args":{"dashboard":"energy","config":{…}}, "why":"add solar card"}]}
apply {"plan_id":"…","key":"…"}
```

- `plan` checks the arguments against the op's schema, runs the preview (a
  diff for config, a list of effects for service ops), flags the risk class
  and returns a plan id. Approvals (HW) attach to that plan id.
- `apply` calls TRON, which records a **device action** in DISC: the intent
  before and the outcome after, using mws-engine's journal intent and
  outcome, so a crash leaves a visible `Unknown`. TRON then calls the hub to
  run the op, and the result and receipt come back. One device holds one
  write at a time (mws holds), and reads don't wait.
- **No new tools for devices.** `device` is a new op type in the existing
  `plan`, so the always-loaded set and its budget don't change.

**Suggestion:** DISC gets a new record kind for device actions (who, which
device, which op, the args digest, the risk class, the approval, the outcome).
It holds no args values that could be secret, and logs stay in I/O TOWER. This
keeps "who changed what" (F-015 #8) in one place for items and for devices.

### 5.3 MCP-to-MCP proxying (HA `mcp_server`, `sawbones-mcp`)

ARCADE is an MCP **client** of each downstream server through rmcp's client,
over Streamable HTTP (or stdio over SSH for `sawbones-mcp` if that is how the
S.A.W. serves it).

- **Downstream tools are not re-exported as top-level tools.** They show up as
  ops named `<device>.mcp.<tool>` in `@device/<id>/ops`. Claude sees one line
  each until it asks for a schema, so 87 tools cost a few hundred tokens only
  when asked for.
- **Calls go through `plan`/`apply`** like any op. Pure reads may skip the
  plan: `get {"ids":["@device/ha/call/<tool>"], "args":{…}}` runs a tool
  classified R0 directly.
- **Classification.** Each plugin carries a table from downstream tool name
  to risk class. It starts from the tool's annotations (`readOnlyHint`,
  `destructiveHint`) and is then fixed by hand. A tool missing from the table
  is HW (unknown, §4.3) and isn't offered.
- **Rug-pull guard.** The hub pins a hash of each downstream tool's
  description and schema. If a tool changes, it drops to "unknown" until it is
  reclassified. Every change goes to I/O TOWER and opens a ticket.
- **Prompt-injection guard.** Downstream descriptions and results are data.
  They are shown inside a marked block, cut to size (the per-call output
  budget, the same as `get`), and never followed as instructions.
- **No token passthrough.** The hub uses its own credential for each
  downstream server and never forwards the client's OAuth token (MCP security
  practice; remote-mcp.md threat 7).
- **Caching.** The hub caches `tools/list` using the 2026-07-28 `ttlMs`. HA's
  server has no notifications, so the hub refreshes on a timer and on a call
  error.
- **HA scope.** **Suggestion:** use the HA MCP server for the Device control
  set (exposed entities) and for whatever the admin set does well. Use typed
  ops on WebSocket/REST/Supervisor for dashboards, registries, integrations
  and add-ons, because those need previews and snapshots, which a
  pass-through can't give.

---

## 6. Plugins for the current devices

### 6.1 Home Assistant (HA Yellow, HAOS)

- **Credential.** A dedicated HA user `flynnos` (admin) with a long-lived
  token, stored on ARCADE (`ha.admin-token`). HA has no scoped tokens, so the
  hub is the scoping layer: risk classes, never-touch guards and HW
  refusals. **Suggestion:** use a token rather than OAuth. A token is simpler
  for a server-to-server client, it is rotatable through the WebSocket API by
  an R3 op, and HA's OAuth expects a browser login.
- **Native door ops:**
  - **R0:** `states`, `history`, `logbook`, `registry.devices`,
    `registry.entities`, `integrations`, `addons`, `backups`, `versions`,
    `config.check`, `repairs`.
  - **R1:** `dashboard.get` and `dashboard.set` (Lovelace, with a JSON diff
    preview); `automation`, `script` and `scene` set and delete (YAML diff);
    `helper.*`; `entity.update` (name, area, labels, exposed to Assist);
    `area.*`.
  - **R2:** `integration.add`, a config flow run as a multi-step plan in
    which each step's form is shown in the preview, and HW-classified if the
    integration matches the protected list; `integration.remove`;
    `addon.install`, `update`, `options` and `restart`; `core.update` (with
    `backup: true`); `os.update`; `host.reboot`; `backup.create` (R1) and
    `backup.restore` (R2).
  - **R3:** `token.rotate`.
  - **`service.call`:** the class comes from the target. A target in
    `protected_entities` or a physical domain (`switch`, `cover`, `lock`,
    `valve`, `siren`) with the `flynnos-hws` label is HW. Everything else is
    R1 or R2 by domain table.
- **MCP door:** the main URL with the Device control and Home Assistant sets,
  with "require admin" left on.
- **SSH door:** the Terminal & SSH add-on, which gives `/config`, `ha` CLI
  scripts (`ha core logs`, `ha supervisor info`, `ha os update`) and file
  repairs. Host root on port 22222 is **off**, and turning it on is Flynn's
  call (§13 Q8).

### 6.2 Solar Assistant (Pi 5), while it lasts

- **Native door:** MQTT, subscribe only (R0 readings into assets, issue #24).
  The ACL on SA's broker, or at least the client, never publishes `set`, and
  a CI test checks that no code path builds a `/set` topic.
- **SSH door:** R2 `sa.update` (SA's own updater), `os.update`, R1 config
  files (snapshot plus diff), and log collection.
- **Never touch:** the "Allow setting changes" toggle, and any file or API
  that holds inverter settings.
- **Retirement path:** when the RS-485 read-only bridges feed HA, the solar
  plugin moves to HA entities and the SA device is removed from config.

### 6.3 S.A.W. (CM4, other team)

- **Native door:** `sawbones-mcp` (F-027), proxied as `saw.mcp.<tool>` (§5.3).
  Its write safety is already mws-engine. The S.A.W. team owns the
  classification table, and FlynnOS adopts it as a floor it can only tighten.
- **SSH door:** repairs and updates, with the S.A.W.'s sshd trusting ARCADE's
  CA for one principal (`saw-ops`). This needs the S.A.W. team's agreement
  (§13).
- **HW:** anything that moves or powers the instrument is HW. The S.A.W.'s
  lit physical button (F-015 #6) is the natural independent layer (§8).

### 6.4 NUC media server, MacBooks, ARCADE

- **NUC:** `linux-host` plus a media plugin later. 15-minute certs cover long
  jobs (D11), and long jobs run detached (`systemd-run`) so they never depend
  on one connection.
- **MacBooks:** a `macos-host` plugin over SSH (Remote Login) for updates,
  `brew`, disk and logs. The Mac also hosts FLYNN KEY (Secure Enclave), which
  no plugin touches.
- **ARCADE itself:** a device in the registry, reached by GRID locally
  without SSH, for R0 and R2 ops. Claude's own `claude` login (F-031) stays
  the maintenance path for ARCADE.

---

## 7. The `shell` tool and approvals

### 7.1 Why a separate tool (and the F-023 trade-off)

- D7 wants the Claude app's per-tool approval on the full shell. That setting
  is keyed by tool name, so the shell must be its own tool. A `device` op
  inside `plan`/`apply` would share `apply`'s "always allow" and never prompt.
- **This conflicts with F-023 #1 and #5**, which say plugins add ops rather
  than tools and risky ops are flagged inside `plan`, with no separate
  dangerous tool. **Suggestion:** a narrow amendment. Add exactly one tool,
  `shell`, which is **not** always loaded (it is found by Claude's tool
  search), is about 150 tokens, and is annotated `destructiveHint: true,
  openWorldHint: true`. It costs no always-loaded budget and a little
  catalogue budget, and the token-budget CI snapshot (#154) counts it.

### 7.2 Shape

```
shell {device, command, why, timeout_s?(≤900), cwd?, detach?}
→ {exit, stdout (capped, masked), stderr (capped, masked), cert_serial, log_id}
```

- It is non-interactive, with no PTY, one command per call (`sh -c`).
  `detach: true` runs the command under `systemd-run` or `nohup` and returns a
  handle whose output is read with `find` on logs.
- The hub signs a 15-minute cert for the device's **shell principal**
  (`<device>-shell`, which allows a PTY-less shell), separate from the ops
  principal (`<device>-ops`, forced-command scripts only, §9).
- Every call is recorded in DISC (device action, class SH: command text,
  device, cert serial, exit status) and in I/O TOWER (output). LIGHTCYCLE
  shows it.
- **Guard rails, even with "always allow":** the hub refuses commands that
  write to the never-touch set (for example SA's settings toggle,
  `/etc/ssh/` CA trust files, and the bridge firmware flasher) by device rule.
  This is a backstop and not a security boundary, because a shell can always
  find another way. The real boundaries are the principals and §8.
- **Scopes (F-030):** `devices:shell` is a new scope. Claude clients get it,
  and Grok never does (D10). The tool is left out of `tools/list` without it.

### 7.3 Approval channels compared

| Channel | Who sees it | Server can verify a human said yes? | Per exact action? | Client support | Fit |
|---|---|---|---|---|---|
| Client per-tool approval (allow once / always) | Flynn in the Claude app | no | no (per tool) | Claude apps, Claude Code (permission rules) | **`shell`**, as Flynn asked: consent UX he controls and can switch to auto |
| MCP elicitation, form mode (2026-07-28 MRTR `input_required`) | Flynn in the client | no (the client returns "accept") | yes | Claude Code yes; desktop, Cowork and web to be probed | a nicer prompt for R2 if the client supports it; not proof |
| MCP elicitation, URL mode → FlynnOS approval page with passkey or Touch ID | Flynn in a browser | **yes** (FLYNN KEY signature over the plan digest) | yes | needs URL-mode support; fallback: the same page linked in the `plan` result or a PORTAL notification | **HW**, and later owner-level steps |
| PORTAL (Mac app) prompt with Touch ID | Flynn on the Mac | **yes** | yes | ours | HW when at the Mac |

**Suggestion:**
- **`shell`:** client per-tool approval only (D7).
- **HW:** a FLYNN KEY signature for the exact plan digest. It is asked for
  through URL-mode elicitation where the client supports it, otherwise
  through a link in the `plan` result and a PORTAL notification.
- **R0–R2:** no prompt. They are logged, with undo (F-024 #6, "no approval
  bottleneck").
- **Form-mode elicitation** is not used as proof of anything.

---

## 8. Hardware safety (D2, D8, HWS)

### 8.1 Three locks for every HW op

1. **Owner approval for the exact action.** The `plan` preview names the
   device, the action, its arguments and limits, and an expiry. Flynn signs
   the plan digest with FLYNN KEY (Touch ID, Secure Enclave). The signing key
   is on the Mac, never on ARCADE, so root on ARCADE (Claude under F-031)
   can't forge it. `apply` checks the signature, and the signature binds that
   plan only, once.
2. **Limits.** Each HW op declares bounds (duration, maximum value, maximum
   repeats, a time window). The preview shows them, the approval signs them,
   and the device side enforces them.
3. **An independent safety layer.** Something outside FlynnOS's control
   checks the action: a device-side interlock that verifies the FLYNN KEY
   signature and limits, a hardware watchdog, a physical button (S.A.W.), or
   a hard-wired limit. **An HW op with no independent layer registered for
   that device is refused.** Claude may propose changes to a safety layer but
   can't deploy them (§8.3).

### 8.2 Solar is not HW-with-approval, it is never

D2 says Claude never changes inverter or charge controller settings, so these
ops are not offered at all. The read path enforces this physically:
- the RS-485 bridges run sensor-only firmware (§2.4);
- SA's "Allow setting changes" stays off and is never touched;
- HA's protected list makes any service call to those entities HW, and the
  solar device rule refuses HW outright.

### 8.3 Never-touch guards

Each plugin lists settings that no op, script or proxied tool may change.
Examples: SA's settings toggle, `TrustedUserCAKeys` and `AuthorizedPrincipalsFile`
on every device, the bridge firmware, and HA entities labelled `flynnos-hws`.

- They are checked in `plan`, so a guarded change is refused with the reason.
- They are watched after the fact: the log plugin alerts (pinned) if one
  changes.
- Changing a guard needs an owner signature. It is a rules change (RULES).

---

## 9. SSH CA, secrets and the GEM page

### 9.1 SSH certificates

- **The CA is on ARCADE** as an OpenSSH user CA plus a host CA.
  - Devices trust it with `TrustedUserCAKeys` and an
    `AuthorizedPrincipalsFile` per account.
  - HAOS's add-on takes `authorized_keys` lines, and a
    `cert-authority ssh-ed25519 …` line should work there (needs a probe).
  - Host certs let the hub check device host keys without trust-on-first-use.
- **Certs last 15 minutes** (D11; `ssh-keygen -s … -V +15m`). OpenSSH checks
  validity at login only, so a session or a detached job that is already
  running carries on after expiry. The hub caches a cert per device and
  principal and signs a fresh one when fewer than 2 minutes remain, before
  any new connection. Plugins never see this. One multiplexed connection per
  device (`ControlMaster`) may be reused within the cert's life.
- **Principals per device:**
  - `<device>-ops`: forced command to the plugin's script runner, which
    allows only listed scripts with typed arguments;
  - `<device>-shell`: a non-PTY shell, for the `shell` tool;
  - `<device>-logs`: forced command, read-only log export (§10).

  Certs carry the device, op, plan id and agent in the key id, so device-side
  `sshd` logs name the plan.
- **SSH client.** **Suggestion:** drive the system OpenSSH `ssh` and
  `ssh-keygen` from Rust as subprocesses. It is proven, supports certs, and
  adds no crypto crate; CLAUDE.md allows shell "where it just drives other
  tools". The alternative is `russh`, which pulls in a crypto backend and
  needs a dependency decision (§13).

### 9.2 Where the keys live (the conflict with F-031)

F-031 gives Claude full sudo on ARCADE, and remote-mcp.md §3 accepts that
Claude-as-root can read anything on ARCADE. D9 asks for the CA key and
hardware secrets to be protected from Claude's sudo. **No software-only design
on the same box can hide a key from root.** The options are:

| Option | Protects against root on ARCADE | Cost |
|---|---|---|
| A. Narrow Claude's sudo to a command allowlist | weak: many allowed commands (package installs, service restarts) can run code as root | changes F-031 |
| B. **CA key in non-exportable hardware** on ARCADE (a security key's PIV slot, or a TPM if ARCADE's board had one), used through PKCS#11 by a small signer service | root **can't copy** the key. It can still ask the signer for certs while it is plugged in, but each signing is logged by the signer, and a cert lives 15 minutes. | one hardware key; a PKCS#11 path (`ssh-keygen -D`) |
| C. **Hardware approvals signed off-box** by FLYNN KEY on the Mac (§8.1) | root **can't forge** an HW approval at all | already the F-015 design |
| D. Touch-required hardware key for the CA | root can't sign without a physical touch | every 15-minute renewal needs a touch, which defeats AI-first |

**Suggestion: B + C, and keep F-031.** "Protected from Claude's sudo" then
means:
- the CA key can't be stolen, and any use of it is logged;
- hardware actions need a signature that ARCADE can't make.

Device credentials (HA token, MQTT logins) stay in GRID's secret store,
readable by root. That is accepted under F-031, and rotation (R3) limits the
damage. §13 Q1.

### 9.3 The secrets store and its tools

- `/var/lib/flynnos/secrets/` is mode 0700 and owned by GRID's user. There is
  one file per secret, plus metadata: name, kind, device, created, rotated,
  expires and who set it. Values are encrypted at rest with a key from the
  hardware key (option B) when present, so a copied backup is useless. The
  store is left out of `export` and backups, like `auth/`.
- **Values never reach MCP.** Reads return metadata only. I/O TOWER's masker
  knows every live value and masks it in all output, `shell` output included.
- **CLI** (Flynn on ARCADE or over SSH):
  `flynnos secrets list | show-meta | add | edit | rotate | remove | import`,
  and `flynnos ca status | rotate | revoke <serial> | trust-bundle <device>`.
  Values are typed with no echo.
- **MCP:** Claude can call R3 ops that rotate a secret **without seeing it**:
  the hub creates the new HA token, stores it, tests it and deletes the old
  one. This meets stage 7's "an API token is rotated without the AI ever
  seeing it". Claude can't add or edit a secret's value. When a value must
  come from Flynn, the op returns a URL-mode elicitation (or a link) to the
  GEM page.
- **The GEM page "Keys and passwords"** (F-016 #4): a generated reference page
  plus a local form served by GRID (loopback, or through `mcp.plotnode.io`
  behind the owner PIN or passkey). It lists every secret's metadata, CA
  status and serials issued, device trust status, and expiries. Its actions
  are add, edit, rotate, remove and revoke cert; editing a value needs owner
  proof. Every action is a DISC record (metadata only) and an I/O TOWER
  event.

### 9.4 Break-glass

Flynn keeps his own SSH key to each device (Secure Enclave on the Mac, a
separate principal `owner`), trusted directly rather than through the CA. It
is not in any store Claude can reach, so if ARCADE is lost Flynn can still get
in and the system stays closed to Claude (D6).

---

## 10. The central log plugin (idea)

- A plugin `logs` pulls from every device into I/O TOWER, with the source
  `device.<id>.<unit>`. **Suggestion: pull first, over SSH**, with the
  `<device>-logs` principal: `journalctl -o json --after-cursor=<c>` on Linux
  hosts, `log show --style ndjson` on Macs, and `ha core logs` and
  `ha supervisor logs` on HAOS, plus HA's `system_log` over WebSocket. It
  keeps a cursor per device and uses no new listener on ARCADE.
- Push later (systemd-journal-upload or syslog to a loopback-plus-LAN
  listener) only when pull lags. A LAN listener is a stage-2 matter (F-007).
- Lines are masked on arrival, the level floor applies, warn and up persist,
  and there is retention per device.
- Alerts: never-touch drift (§8.3), failed updates, disk full, unexpected sshd
  logins (any login without a CA cert other than `owner`).

---

## 11. Clients and scopes (D10, F-030)

New scopes in `flynnos-auth`'s registry:
- `devices:read`: R0 ops and the registry;
- `devices:write`: R1, R2 and R3 ops;
- `devices:shell`: the `shell` tool.

HW needs FLYNN KEY on top of `devices:write`.

- **Claude clients** (stdio over SSH, Claude remote, Claude Code) get all
  three, the same everywhere. F-030 shipped Claude Code's remote client with
  read-only preselected and switched off. D10 suggests preselecting
  read+write+shell when it's turned on. That is a small change to F-030 #4 and
  goes in §13.
- **Non-Claude clients** get `devices:read` only, and the config check refuses
  anything more for them for now.
- Identity, audit and revocation are as in remote-mcp.md. Every device action
  records the agent and grant.

---

## 12. Probes before building (Claude can do these)

1. Does HA accept a long-lived token as a Bearer on `/api/mcp`? What does the
   admin "Home Assistant" set's `tools/list` contain on the current HAOS?
2. Do the WebSocket admin commands (`lovelace/config/save`,
   `config/device_registry/*`, config flows, `supervisor/api`) work with the
   `flynnos` admin token on the HA Yellow's version?
3. Does the SSH add-on accept a `cert-authority` line and principals?
4. Does the Claude desktop app, Cowork or claude.ai support URL-mode
   elicitation (`input_required`) from a custom connector?
5. Which EG4 charge controller model is it, does it speak Modbus RTU on
   RS-485, and is there a register map?
6. Does Solar Assistant give SSH access, and how is it updated from a shell?

---

## 13. Open questions for Flynn (yes/no, about 5 per round)

Round 1. External AI positions: not asked yet. They are gathered in the review
round before these go to Flynn, as the working rules require.

1. **Keys versus Claude's sudo (conflicts with F-031).** Keep Claude's full
   sudo, put the SSH CA key in a hardware security key on ARCADE (root can use
   it, logged, but can't copy it), and have every hardware action signed by
   your Touch ID key on the Mac (root can't fake it)? **Claude: yes.**
2. **One extra tool (conflicts with F-023 #1 and #5).** Add a single `shell`
   tool, loaded on demand rather than always, so the Claude app asks you per
   tool? **Claude: yes.**
3. **Hardware approval.** A Touch ID approval of the exact action (through a
   link or page the Claude app opens, or the Mac app), and hardware ops
   refused on any device with no independent safety layer? **Claude: yes.**
4. **Solar read path.** Feed the EG4 charge controllers to HA through small
   read-only RS-485 bridges whose firmware can only read, with that firmware
   on the never-touch list? **Claude: yes.**
5. **HA login.** A dedicated HA admin user for FlynnOS with a long-lived
   token, kept only on ARCADE and rotated by FlynnOS without Claude seeing
   it? **Claude: yes.**

Round 2:

6. Drive the system's own `ssh` and `ssh-keygen` instead of adding a Rust SSH
   library? **Claude: yes.**
7. Logs: pull over SSH first, with no new listener on ARCADE? **Claude: yes.**
8. HAOS host root (port 22222): keep it off, and switch it on only by your
   own hand for a repair? **Claude: yes.**
9. Keep your own break-glass SSH key on each device, outside the CA and out
   of Claude's reach? **Claude: yes.**
10. When Claude Code's remote login is turned on, preselect full device
    access like the other Claude clients (a small change to F-030 #4)?
    **Claude: yes.**

Also needed, not yes/no:
- the S.A.W. team's agreement to trust ARCADE's CA, and to own the
  `sawbones-mcp` risk table;
- the EG4 controller model (probe 5);
- whether HA on the LAN gets TLS.

---

## 14. Build order (after approval)

1. `flynnos-devices` hub: registry, `@devices` reads, the plugin trait, risk
   classes, and a fake device for tests (the virtual ARCADE).
2. `device` op type in `plan`/`apply` through TRON, the DISC record kind, and
   holds.
3. Secrets store, CLI and masker hook, then the CA signer (software key in
   tests, hardware key on the box), cert cache and renewal, and the
   `linux-host` plugin.
4. The `shell` tool, `devices:*` scopes and the token-budget snapshot update.
5. The HA plugin (native, MCP proxy, SSH), then Solar Assistant read-only,
   then the S.A.W. proxy, NUC and Macs.
6. The FLYNN KEY approval page and HW gate, then the log plugin and the GEM
   page.

Each step is its own PR, green before the next.
