# FlynnOS device access: research and design (draft v3)

Status: **approved v3 (F-032 #4); steps 1 to 3 of §14 are built** (#172,
#178, #184; tracker issue #171, still open for steps 4 to 7). Flynn's
requirements are from 2026-12-06 (his words are in the private design repo's
`docs/source/`), and v3 follows his changes at 13:18. Claude's suggestions
are marked **Suggestion**. What exists in code today: `crates/flynnos-devices`
(hub, plugin trait, op router, fake device, secrets store, masker, `arcade`
plugin) and the `device` op in `plan`/`apply` through TRON.
**Removed (FT-1723, F-090):** the SSH CA and the `linux-host` plugin (§9.1,
§9.2 and D11 below). The `device` tool reaches machines with ARCADE's own key
and pinned host keys instead (`crates/flynnos-devices/src/reach.rs`).
**What runs today is in the next section.** Where it differs from the design
below, the next section is right.

## What runs today

- **Tools:** `device`, `device_copy`, `home_assistant`, `tv` and `screen`.
  `device` replaces the `shell` tool of §7.
- **Login:** one permanent key, made and kept on ARCADE, lets FlynnOS in as
  `claude` on every device, with passwordless sudo. The key is not limited to
  ARCADE's address (no `from=`) and there is no command to rotate or revoke
  it: whoever holds a copy and can reach a device over SSH gets in until that
  device's `authorized_keys` is edited. There are no certificates.
- **Host keys:** the key the setup line gave is pinned; without one, the first
  contact is remembered. A changed identity is refused.
- **New devices:** the setup line puts a device on the list as `waiting`.
  Nothing reaches it before Flynn says yes. A device that moved or changed
  its login or SSH port waits for a yes again.
- **Commands:** each is written to the ledger before it is sent, and runs as a
  job under `~/.hydrap0id/jobs/J-n` on the device, kept 14 days.
- **Not built:** the Solar Assistant, S.A.W. proxy, NUC and Mac plugins (step
  5), the EG4 gate (step 6, §8) and the log plugin (step 7). The round-2
  questions in §13 are still open. So no code gates an EG4 setting: asking
  Flynn first is an instruction to the agent only.

History:
- v1: first draft.
- v2: the independent review (M1–M10) and the external AIs' round 1.
- **v3 (Flynn, 13:18):**
  - EG4 settings are allowed through Home Assistant, each gated by a Touch ID
    press on the Mac plus a cited safety case.
  - Solar Assistant gets full maintenance access, shell included.
  - The read-only RS-485 bridges are dropped.
  - Home Assistant has no default hardware approvals; Claude builds freely.
  - Touch ID approval is used only for EG4 settings.
  - The S.A.W. follows its own team's HWS rules.

  Flynn accepts the risks this leaves (§1.1).

Inputs:
- Decisions: F-015 §6 and §8, F-017, F-019, F-023, F-029, F-030, F-031.
- Docs and issues: `docs/design/remote-mcp.md`, `docs/design/kernel.md`,
  issues #71 and #24.
- Standards: MCP 2026-07-28, MWS, Hardware Write Safety 0.1, Anthropic's Model
  Hardware Standard (F-002).

---

## 0. ELI5

- **ARCADE is the front desk.** Claude reaches every device through FlynnOS on
  ARCADE, which holds all the keys. If ARCADE is off, the doors stay shut,
  provided nothing else (such as a direct Home Assistant connector) bypasses
  it.
- **Two doors per device:** the device's own API or MCP server for normal
  work, and SSH for repairs, updates and logs.
- **Claude builds freely.** It does Home Assistant dashboards, automations,
  integrations and add-ons, and maintains Solar Assistant, shell included.
  Everything is previewed, logged, and undoable where the device allows.
- **One thing needs Flynn's finger:** changing a setting on the EG4 charge
  controllers or inverters. Claude writes a short safety case with sources
  (the maker's limits, the battery specs, current readings, why the new value
  is safe). Flynn reads it on his Mac and presses Touch ID for that exact
  setting and value. Only then does FlynnOS send it to Home Assistant.
- **The honest part.** That check runs on ARCADE, where Claude is root
  (F-031). So it guards against mistakes, not against Claude. Claude could
  also reach those settings through Home Assistant admin or Solar Assistant's
  shell. Flynn accepts this: "you and I will be working together".
- **The raw shell is a separate tool**, so the Claude app asks about it on its
  own. Flynn picks the setting.
- **SSH keys are 15-minute passes.** A GEM page and a set of commands manage
  every key and password.

---

## 1. Requirements

| # | Requirement (Flynn, 2026-12-06; v3 changes at 13:18) |
|---|---|
| D1 | **AI-first.** Claude does the work, with admin-level access where useful (Home Assistant admin: dashboards, adding devices, end-to-end configuration). |
| D2 | **EG4 settings (13:18).** Changing settings on the actual EG4 charge controllers or inverters is allowed through Home Assistant's EG4 integration. **Every** such change needs (a) a physical approval press on Flynn's Mac (FLYNN KEY Touch ID through PORTAL), bound to the exact setting and value, and (b) a safety case attached by Claude, with citations: manufacturer spec and limits, current state, battery specs, and why the new value is within limits. This is the only approval-gated class for solar. |
| D3 | **Hub and spoke.** Claude reaches devices only through FlynnOS on ARCADE. All keys and credentials live on ARCADE. |
| D4 | **Two doors per plugin:** native (API, MCP or MQTT) and SSH (repairs, OS updates, later a central log server). Each plugin is modular. |
| D5 | **Devices:** two MacBooks, ARCADE, Home Assistant (HA Yellow, CM4 2 GB, HAOS), Solar Assistant (Pi 5), S.A.W. (CM4, other team, `sawbones-mcp`, plus SSH), the Intel NUC media server. More later. |
| D6 | **Few tools.** A device registry (`get @devices`) with typed ops through `plan`/`apply`. Everything is logged to I/O TOWER. The system fails closed if ARCADE is down. |
| D7 | **Scripts first, full shell second.** The shell is its own MCP tool under the Claude app's per-tool approval, with the setting Flynn chooses. |
| D8 | **Solar Assistant (13:18):** full maintenance access, shell included, with no read-only restriction. |
| D9 | **Home Assistant (13:18):** no default hardware approvals (unknown domains, automations, scripts and so on). Claude builds freely, and Flynn accepts the risk. Logging and undo stay. |
| D10 | **S.A.W. (13:18):** hardware motion follows the S.A.W. team's own HWS rules. Whether FlynnOS adds its own approval is an open question (§13). |
| D11 | **SSH CA on ARCADE** with 15-minute certs (13:02). A running session isn't cut when its cert expires, because expiry only matters at login, and plugins renew certs for new connections without fuss. The CA key is protected from Claude's sudo as far as hardware allows (§9.2). A management toolset and a GEM page handle keys and passwords. |
| D12 | **Clients.** Any Claude client, local or remote, gets the same full device access. Non-Claude clients (for example Grok) are read-only for now. |

### 1.1 What is enforced, and the risks Flynn accepts

| Thing | Enforced where | Holds against root-Claude on ARCADE? | Flynn's position |
|---|---|---|---|
| Logging (DISC, I/O TOWER), previews, undo, rate limits, scopes, masking | GRID on ARCADE | **no**: root can change GRID. They catch mistakes and make actions visible. | accepted |
| EG4 setting gate (Touch ID plus safety case) | GRID on ARCADE checks the signature before calling HA. PORTAL on the Mac renders the request and signs it. | **no.** The EG4 gear can't check a signature itself, and Claude also holds HA admin (it could call the HA service directly, or edit an automation), SA's shell, and root on ARCADE. | **accepted** (13:18). It is a working agreement and a guard against mistakes, not a lock. |
| HA hardware (relays, covers, locks…) | nothing beyond logging and undo | n/a | **accepted** (D9) |
| SA and the inverters it talks to | nothing beyond logging; SA's own "Allow setting changes" switch | **no**: Claude has SA's shell | **accepted** (D8) |
| S.A.W. motion | the S.A.W.'s own HWS rules and firmware (its lit button, F-015 #6) | **yes**, to the extent the S.A.W. checks on the device | the S.A.W. team's rules (D10) |
| CA key | non-exportable hardware key (§9.2) | can't be copied; can be used | Q6 |
| FLYNN KEY | Mac Secure Enclave, Touch ID per signature, PORTAL only | **yes**: root on ARCADE can't make an approval. It can bypass the need for one (row 2). | — |

The classes and gates in this design are the boundary for ordinary work and
mistakes. Nothing on ARCADE is a safety boundary against Claude, and v3 says
so on purpose.

---

## 2. Research

### 2.1 Home Assistant's MCP server (`mcp_server`)

Source: <https://www.home-assistant.io/integrations/mcp_server/> (fetched 2026-12-06).

- **Two tool sets:**
  - Device control (Assist): exposed entities only.
  - Home Assistant: admin-only, everything.

  Each set has its own URL; the main one is `/api/mcp`.
- **Options:** require admin (on by default), and read-only (off by default).
- **Auth:** OAuth 2.0 with PKCE and Client ID Metadata Documents, with no
  client secret. Long-lived tokens on `/api/mcp` need a probe (§12).
- **Transport:** HTTP. Tools, prompts and one resource; no sampling or
  notifications.
- **HA has no scoped tokens.** Admin is all-or-nothing, and even a non-admin
  user can call any service
  (<https://community.home-assistant.io/t/llm-admin-tools/1032077>).
- **ARCADE can be an MCP client of HA** over Streamable HTTP on the LAN.
- **Unofficial `ha-mcp`** (MIT, 87 tools; <https://github.com/homeassistant-ai/ha-mcp>)
  is a checklist for typed ops, not something to re-export.

### 2.2 Home Assistant's MCP client (`mcp`)

<https://www.home-assistant.io/integrations/mcp/>. HA can be an MCP client
for its own agents (Streamable HTTP, then SSE; tools only; OAuth). It could
later let HA's voice assistant call FlynnOS as a limited client. It is not on
the device path.

### 2.3 HA admin through REST, WebSocket and Supervisor

- **REST** (<https://developers.home-assistant.io/docs/api/rest/>) and
  **WebSocket** (<https://developers.home-assistant.io/docs/api/websocket/>)
  use a long-lived token. The admin WebSocket commands the frontend uses
  (registries, `config_entries` and flows, `lovelace/config/save`,
  `auth/long_lived_access_token`) are undocumented. The plugin pins them per
  HA version and tests them on a real HAOS image.
- **Supervisor**
  (<https://developers.home-assistant.io/docs/api/supervisor/endpoints/>)
  covers add-ons, backups, core and OS updates, host reboot and logs. It is
  reached through Core's WebSocket proxy (probe) or the `ha` CLI.
- **SSH add-on**
  (<https://github.com/home-assistant/addons/blob/master/ssh/DOCS.md>) gives
  a container with `/config` and the `ha` CLI. A shell there can read HA's
  `secrets.yaml` and `.storage`, so it counts as full HA admin. Host root on
  port 22222 needs a USB `CONFIG` stick and "is not for end users"
  (<https://developers.home-assistant.io/docs/operating-system/debugging/>).

### 2.4 EG4 in Home Assistant, and Solar Assistant

- **No official (core) HA integration for EG4 was found.** The integration
  people use is the community **EG4 Web Monitor** (HACS)
  (<https://community.home-assistant.io/t/integration-eg4-web-monitor-home-assistant-integration/929930>):
  - **devices:** EG4 inverters (FlexBOSS, 18kPV, 12kPV, XP), GridBOSS and
    batteries. **Charge controllers are not listed**, so whether it supports
    Flynn's two controllers is a probe (§12);
  - **connections:** cloud API (30 s), local Modbus TCP, the Wi-Fi dongle,
    or USB/RS-485 serial (5 s). In "Hybrid" mode the cloud is a fallback
    path for control writes;
  - **writable entities:** switches, numbers (SOC, current, power and
    voltage limits), selects (modes), time windows, and firmware **update**
    entities. Its warning: "Control entities write settings to your
    inverter — use at your own risk".
- **Implication for D2:** the gate (§8) treats every writable entity of that
  integration as an EG4 setting, `update.*` included, along with any writable
  entity on a device whose manufacturer is EG4 from any other integration.
  **Suggestion:** use local-only mode without cloud credentials, so HA is the
  only path the integration writes through (Q1).
- **Solar Assistant MQTT** (<https://solar-assistant.io/help/integration/mqtt>,
  <https://solar-assistant.io/help/home-assistant/adjust-settings>): writes
  to `.../set` are **off by default**, behind "Allow setting changes". SA
  talks to the inverters itself, so SA's shell can change settings outside
  the gate (accepted, §1.1). **Suggestion:** keep that switch off, so routine
  setting changes all go through the gated HA path (Q3).

### 2.5 MCP elicitation and client approvals

- **MCP 2025-11-25 elicitation**
  (<https://modelcontextprotocol.io/specification/2025-11-25/client/elicitation>):
  form mode (visible to the client, never for secrets) and URL mode (a server
  page).
- **MCP 2026-07-28**
  (<https://modelcontextprotocol.io/specification/2026-07-28/changelog>)
  replaces server-sent elicitation with Multi Round-Trip Requests
  (`input_required`).
- **Client support:** Claude Code has dialogs
  (<https://code.claude.com/docs/en/mcp>). Desktop app and Cowork support
  needs a probe.
- **Per-tool approval in Claude apps** is keyed by tool name, and the server
  can't see whether the prompt was shown.

---

## 3. Shape

```
 Claude (Mac app, Cowork, web, phone, Claude Code) ── stdio over SSH (F-029) / mcp.plotnode.io (F-030)
                     │  tools: brief find get plan apply … + shell (deferred)
                     ▼
 ARCADE ─ GRID (gridd) ────────────────────────────────────────────────────────────────┐
 │ flynnos-mcp → TRON (plan/apply, DISC record of every device action)                │
 │ devices hub (`flynnos-devices`): registry · plugins · op router · classes · masker  │
 │   EG4 gate: safety-case check + FLYNN KEY signature check (advisory vs root, §1.1) │
 │   doors: http/ws (HA) · mcp-client (HA, sawbones-mcp) · mqtt · ssh (15-min certs)   │
 │ secrets store (GRID's user)      CA signer (hardware-held key, §9.2)              │
 └──────┬──────────────┬───────────────┬──────────────┬─────────────────┬────────────┘
        ▼              ▼               ▼              ▼                 ▼
   HA Yellow      Solar Assistant   S.A.W. (CM4)   NUC media      MacBooks
   + EG4 integr.  (full, shell)     sawbones-mcp                   PORTAL + FLYNN KEY
     ▼                              + its own HWS                  (Touch ID per signature)
   EG4 charge controllers / inverters
```

- **Only the hub holds device credentials** (D3).
- **Fails closed** (D6): with ARCADE down, nothing reaches a device, and
  certs expire within 15 minutes. This holds **only if nothing bypasses
  ARCADE**, such as HA's own remote access or an HA MCP connector added
  straight to a Claude account. The design says neither may exist, and the
  log plugin flags unexpected HA logins.

---

## 4. The plugin model

### 4.1 Manifest (Rust type, registered at start)

```rust
pub struct DevicePlugin {
    pub kind: &'static str,                 // "home-assistant", "solar-assistant", "saw", "linux-host", "macos-host"
    pub doors: &'static [DoorSpec],         // native and ssh
    pub ops: Vec<DeviceOp>,
    pub scripts: &'static [ScriptSpec],     // shipped scripts, run over ssh
    pub credentials: &'static [CredSpec],   // names and kinds only
    pub secret_patterns: &'static [Pattern],// for the masker (9.3)
    pub classify: fn(&OpCall) -> Risk,      // generic calls and proxied tools
    pub logs: Option<LogSpec>,
    pub settings: SettingsType,             // typed section of flynnos.toml (F-017 #10)
}
pub struct DeviceOp {
    pub name: &'static str,                 // "ha.dashboard.set"
    pub version: u32,
    pub door: Door,
    pub risk: Risk,
    pub scope: Scope,                       // devices:read | devices:write
    pub args: Schema,
    pub preview: fn(&Ctx, &Value) -> Result<Preview, Problem>,  // reads only unless `preview_writes`
    pub run: fn(&Ctx, &Value) -> Result<Outcome, Problem>,
    pub undo: Option<fn(&Ctx, &Snapshot) -> Result<Outcome, Problem>>,
}
```

Rules:
- Every op has a preview. A preview that changes state (an HA config flow) is
  marked `preview_writes` and needs `devices:write`.
- Every write saves a snapshot first. Undo compares the current state with
  what the op wrote before it restores, and shows a conflict rather than
  overwriting.
- Plugins name credentials and the hub injects them. Results pass the masker.
- A `linux-host` base plugin gives the common SSH ops (`os.update.*`,
  `service.restart`, `disk.usage`, `logs.tail`, `reboot`).

### 4.2 Config (F-017, `flynnos.toml`)

```toml
[[device]]
id = "ha"
plugin = "home-assistant"
[device.native]
url = "http://homeassistant.local:8123"   # LAN only; TLS recommended
mcp = "/api/mcp"
credential = "ha.admin-token"              # by name only (F-017 #6)
[device.ssh]
host = "homeassistant.local"
port = 22                                   # the SSH add-on, not host 22222
[device.eg4]
integrations = ["eg4_web_monitor"]          # writable entities of these = EG4 settings (§8)
manufacturers = ["EG4"]                     # and any writable entity on such devices
battery_asset = "AS-…"                      # battery specs used by the safety case

[[device]]
id = "solar"
plugin = "solar-assistant"
[device.native]
mqtt = "solar-assistant.local:1883"
credential = "solar.mqtt"
[device.ssh]
host = "solar-assistant.local"
```

### 4.3 Risk classes

| Class | Means | Gate (in GRID; advisory vs root-Claude, §1.1) |
|---|---|---|
| **R0 read** | changes nothing | `devices:read`; logged |
| **R1 config** | reversible software config, snapshot taken | `devices:write`; `plan`/`apply`; diff; undo |
| **R2 service** | interrupts a service or is hard to reverse (restart, update, reboot, integration add or remove, restore) | `devices:write`; flagged in the preview (F-023 #5); backup first where possible; rate limits (for example 1 reboot per device per 10 minutes) |
| **R3 secret** | creates, changes or reveals a credential | secrets tools only (§9.3) |
| **SH shell** | any command | `devices:shell` plus the client's per-tool approval (§7) |
| **EG4 setting** | writes a setting on an EG4 charge controller or inverter, or its firmware | `devices:write` plus the safety case plus a FLYNN KEY Touch ID signature for the exact setting and value (§8) |

There is **no default hardware class for HA** (D9). An unknown HA domain or
service is R1 if it can be snapshotted, else R2: logged, previewed and
rate-limited, with no approval. **Suggestion:** have plugin classifiers and
proxy tables fall back to R2 for anything unknown, never to "refused".

### 4.4 Scope checks

Scopes are checked per op type inside `get`, `plan` and `apply`, before any
preview or door:
- R0 needs `devices:read`;
- writes, writing previews, safety-case submissions and approval requests
  need `devices:write`;
- `shell` needs `devices:shell`.

So a read-only client can't trigger writes or approval requests.

---

## 5. Tools and token budget (F-023)

### 5.1 The registry

- `get @devices` returns one line per device.
- `get @device/<id>` returns a summary and op groups.
- `get @device/<id>/ops` returns op names and hints; `.../ops/<op>` returns
  the full schema.
- `find {view:"logs", filter:{source:"device.<id>"}}` returns device logs.

Device text (logs, entity names, proxied results, command output) is returned
in a marked untrusted-data block and is never treated as instructions.

### 5.2 Ops through plan/apply

```json
plan  {"ops":[{"op":"device","device":"ha","action":"ha.dashboard.set",
                "args":{"dashboard":"energy","config":{…}}, "why":"add solar card"}]}
apply {"plan_id":"…","key":"…"}
```

- `plan` checks scope and arguments, runs the preview, flags the class and
  returns a plan id. For EG4 settings it also checks the safety case (§8.2).
- `apply` makes TRON record a **device action** in DISC (intent and outcome
  through mws-engine's journal), then runs the op. One write runs per device
  at a time.
- There are no new tools for devices: `device` is an op type in `plan`.
- The token-budget CI snapshot (#154) adds `shell` and sample outputs of
  `@devices`, `@device/<id>` and the ops catalogue for a fake HA with 100
  ops.

### 5.3 MCP-to-MCP proxying (HA `mcp_server`, `sawbones-mcp`)

- ARCADE is an rmcp client of each downstream server.
- Downstream tools become catalogue ops `<device>.mcp.<tool>`, not top-level
  tools.
- **Classification:**
  - from each tool's annotations, defaulting to R2 for unknown tools;
  - **except EG4:** an HA intent tool call whose targets resolve to an EG4
    setting entity, or **can't be resolved** (for example "set everything in
    the solar shed"), is an EG4 setting;
  - S.A.W. tools follow the S.A.W. team's table (§6.3).
- **Full-schema pinning:** a changed tool definition is logged, opens a
  ticket, and is re-classified (it drops to R2, or to EG4 setting if it can
  touch EG4 entities).
- No token passthrough. `tools/list` is cached by `ttlMs`.

---

## 6. Plugins for the current devices

### 6.1 Home Assistant (HA Yellow, HAOS)

- **Credential:** a dedicated HA admin user `flynnos` with a long-lived
  token, kept on ARCADE and rotated by an R3 op (test rotation first,
  §12).
- **Claude builds freely (D9):**
  - **R0:** states, history, registries, integrations, add-ons, backups,
    versions, `config.check`, repairs.
  - **R1:** dashboards (JSON diff), automations, scripts, scenes, helpers,
    entity metadata, areas.
  - **R1/R2:** any service call, by a domain table, with unknown treated as
    R2.
  - **R2:** `integration.add` (`preview_writes`) and remove; add-on install,
    update, options and restart; core and OS update (backup first); reboot;
    restore.
  - **R3:** token rotation.
- **EG4 settings (D2):** any service call that writes an EG4 setting entity
  (§4.2 `[device.eg4]`) goes through the EG4 gate (§8). That covers `number`,
  `select`, `switch`, `time`, `button` and `update` on those entities, and
  `homeassistant.turn_*` or intent tools that target them.
- **Automations and scripts that would change EG4 settings later:** creating
  or editing one is a choice for Flynn (Q2). **Suggestion:** creating or
  editing such an automation or script goes through the EG4 gate once, with
  the allowed value range in the signed payload. It then runs without a
  press each time, and the log plugin alerts if it ever writes outside that
  range.
- **MCP door:** Device control plus the Home Assistant sets, classified per
  §5.3.
- **SSH door:** the add-on (container), counted as SH, for `ha` CLI scripts
  and repairs. Host root on port 22222 stays off unless Flynn turns it on
  (Q9).

### 6.2 Solar Assistant (Pi 5)

- **Full maintenance access (D8):** SSH with a shell principal, SA updates,
  config files (snapshot and diff), OS updates, logs.
- **Native door:** MQTT. Readings feed assets (issue #24).
- **EG4 settings through SA:** any FlynnOS op that publishes to an SA `set`
  topic, or edits SA settings that change the inverters, is an EG4 setting
  and goes through the gate. A raw `shell` command on SA isn't gated; that
  risk is accepted (§1.1). **Suggestion:** keep "Allow setting changes" off,
  so routine changes go through the gated HA path (Q3).
- When SA is retired, this plugin is removed from config.

### 6.3 S.A.W. (CM4, other team)

- **Native door:** `sawbones-mcp` (F-027), proxied. The S.A.W. team's risk
  table and **HWS rules govern motion (D10)**. Their device-side checks and
  lit button are the safety layer. FlynnOS adds no approval of its own unless
  Flynn says so (Q4).
- **SSH door:** `saw-ops` and `saw-shell` principals trusting ARCADE's CA.
  This needs the team's agreement. The S.A.W. has no real-time clock, so its
  sshd should start trusting the CA only after NTP sync.

### 6.4 NUC, MacBooks, ARCADE

- **NUC:** `linux-host`. Long jobs are detached (`systemd-run`) so they never
  depend on one cert or connection.
- **MacBooks:** Claude's Mac principals map to a **non-admin** macOS account
  that can't modify PORTAL, read Flynn's keychain or use FLYNN KEY. FLYNN KEY
  is a Secure Enclave P-256 key: biometry is required on every signature,
  and only PORTAL's signed code can use it. This keeps the EG4 approval
  screen honest, even though the gate behind it is advisory.
- **ARCADE:** a registry device, reached locally. Claude's `claude` login
  (F-031) stays the maintenance path.
- **ARCADE's narrow tools (built, FT-190, F-059.2):** the `arcade` plugin,
  door `local` (no network: flynnosd runs `/usr/bin/journalctl` and
  `/usr/bin/systemctl` itself with fixed argument lists, never a shell).
  Turned on by a `[[device]] id = "arcade" plugin = "arcade"` section;
  `[device.arcade]` holds the unit allowlist and the caps. They are **in
  addition to** the full shell; the shell is made harder to reach only after
  Flynn agrees these meet his needs.

  | op | class | args | what |
  |---|---|---|---|
  | `arcade.logs.tail` | R0, recorded, local callers only | `unit` (allowlisted), `lines` 1..500 (capped by `max_lines`) | `journalctl --namespace=flynnos --unit=U` tail, masked (secret values, token shapes, private-key blocks incl. PGP, `password=`-style pairs with quoted or spaced values, `Authorization`/`Cookie` headers to the end of the line, URL passwords), lines cut to 400 chars, text to 7000 |
  | `arcade.service.status` | R0 | `unit` (allowlisted) or none for all | load, active, sub, result, restarts, memory, since |
  | `arcade.deploy.status` | R0 | none | `/health` body, the installed build (`<sha> <epoch>` from `arcade-update.sh`'s state file), its time as the last deploy, `.prev` files and whether a rollback is ready, whether the running flynnosd is the installed file |
  | `arcade.backup.now` | R2 | none | `systemctl start --no-block --no-ask-password -- sea-backup.service`; once per 10 minutes; refused while the unit runs |

  Reads apply without a plan. Status and deploy reads leave no record; a
  log read leaves one `read` record (who, when, why, the unit and the line
  count asked, the summary; never the text) and returns nothing if that
  record can't be written. Log reads are refused to the remote connector
  (`Grant.remote`, `OpSpec.local_only`): a remote agent with `devices:read`
  reaches only `service.status` and `deploy.status`, and with
  `devices:write` also `backup.now`. `backup.now` needs a plan (the preview
  shows the command, the unit's state and the newest backup), apply writes
  the intent and outcome records, and its 10-minute limit is stamped only
  when the start succeeded (or timed out). One `arcade` device per box.

  **Logs come from FlynnOS's own journal namespace, never the system
  journal.** flynnosd, flynnos-preview, flynnos-periscope and flynnos-copy
  set `LogNamespace=flynnos`, so their lines go to
  `systemd-journald@flynnos` and are read with `journalctl
  --namespace=flynnos`. flynnosd runs as `flynnos` without sudo and in no
  journal group; it gets read access to that one namespace's directory by an
  ACL. Ops steps, once, on ARCADE:

  1. `printf '[Journal]\nStorage=persistent\n' | sudo tee /etc/systemd/journald@flynnos.conf`
     (so the namespace lives under `/var/log/journal`, where an ACL
     survives a reboot);
  2. install the units from this repo (`sudo flynnosd install` rewrites
     flynnosd's and the preview's; copy the `scripts/*.service` ones), then
     `sudo systemctl daemon-reload` and restart them, so the namespace
     directory exists;
  3. `sudo setfacl -R -m u:flynnos:rX -m d:u:flynnos:rX /var/log/journal/$(cat /etc/machine-id).flynnos`
     (the default ACL makes journal files written later readable too);
  4. for `sea-backup` lines, a drop-in with `[Service]` / `LogNamespace=flynnos`
     on the box's `sea-backup.service` (it is not in this repo).

  What moves: `journalctl -u flynnosd` now needs `--namespace=flynnos`
  (arcade-update.sh and the copy runbook say so). systemd's own lines about
  a unit (started, stopped, failed) stay in the system journal, which
  flynnosd cannot read; `arcade.service.status` gives the state, result and
  restart count instead. Without the ACL, `journalctl` hints at missing
  permissions and the op answers `not_permitted` with these steps.

  `backup.now` needs a polkit rule allowing `flynnos` to `start` exactly the
  backup unit, from flynnosd's process only:

  ```js
  // /etc/polkit-1/rules.d/50-flynnos-backup.rules
  polkit.addRule(function (action, subject) {
    if (action.id == "org.freedesktop.systemd1.manage-units" &&
        action.lookup("unit") == "sea-backup.service" &&
        action.lookup("verb") == "start" &&
        subject.user == "flynnos" &&
        subject.system_unit == "flynnosd.service") {  // polkit 121+ (trixie: 126)
      return polkit.Result.YES;
    }
  });
  ```

  On a polkit older than 121, drop the `system_unit` line. Without the rule
  the op answers `not_permitted` with this step in its fix.

---

## 7. The `shell` tool (unchanged in v3): superseded by `device`, see "What runs today"

- **Why a separate tool:** the Claude app's per-tool approval is keyed by
  tool name (D7). This conflicts with F-023 #1 and #5. **Suggestion:** a
  narrow amendment adding exactly one tool, `shell`: deferred, about 150
  tokens, annotated `destructiveHint` and `openWorldHint`, and counted in the
  budget.
- **Shape:**
  `shell {device, command, why, timeout_s?(≤900), cwd?, detach?} → {exit, stdout, stderr, cert_serial, log_id}`.
  Non-interactive, no PTY, using the device's `-shell` principal.
- **Recording:** DISC stores the command **after masking**, plus a hash of
  the raw command. Output goes to I/O TOWER, masked before it is cut to size.
- **Approval:** the Claude app's per-tool setting, Flynn's choice. Switching
  it to "always allow" removes the only per-command human check. The doc
  records that, and Flynn accepts it.
- **Scope:** `devices:shell`, for Claude clients only.

Approval channels compared (for the EG4 gate):
- **Client per-tool approval:** per tool, not per action, and can't be
  verified by the server.
- **Form elicitation:** per action, but the "accept" comes from the client.
- **URL elicitation:** only a pointer to PORTAL.
- **PORTAL with Touch ID** renders the exact request and signs it. **Used
  for EG4 settings.**

---

## 8. The EG4 setting gate (D2)

### 8.1 What counts

- Any write to an EG4 charge controller or inverter setting, through any
  FlynnOS op:
  - HA service calls on EG4 setting entities;
  - HA MCP intent tools that resolve, or fail to resolve, to them;
  - SA `set` topics and SA setting edits;
  - firmware `update.*` on EG4 devices.
- Creating or editing automations or scripts that would write them (if Flynn
  says yes to Q2).
- **Not counted:** reads; Home Assistant work unrelated to EG4; raw `shell`
  commands (accepted, §1.1).

### 8.2 The safety case (Claude attaches it in `plan`)

A typed object, stored as a blob and hashed into the approval:

| Field | Content |
|---|---|
| `setting` | the device, entity or register name, unit, current value, proposed value |
| `manufacturer_limits` | the allowed range and conditions, each with a **citation** (a manual or spec-sheet asset in FlynnOS, or a URL, plus the page or section, and a quoted line) |
| `battery` | the relevant battery specs (chemistry, voltage and current limits, temperature limits), cited the same way, from the battery asset (`battery_asset`) |
| `current_state` | live readings that matter (SOC, voltages, currents, temperatures, mode), with HA entity ids and timestamps |
| `reasoning` | why the new value is within every limit, in plain words |
| `rollback` | the old value, and how to restore it |

Mechanical checks in `plan`. They are advisory, but they catch mistakes. Each
one refuses the plan if it fails:
- every field is present and every limit has at least one citation;
- the readings are under 5 minutes old;
- the proposed value is inside every cited numeric range and inside the
  entity's own HA min and max;
- the cited assets exist.

**Claude can't check that a citation says what it claims.** Flynn reads it on
the approval screen.

### 8.3 The approval

1. `plan` builds a canonical payload with a fixed field order:
   - device and entity;
   - setting name, old value and new value (or the allowed range for an
     automation);
   - op and op version;
   - plan id;
   - expiry (for example 10 minutes);
   - the safety-case hash.
2. **PORTAL on the Mac** parses the payload and renders it itself ("EG4
   controller 2: absorption voltage 56.4 V → 56.0 V, expires 14:05"), with
   the safety case next to it and the citations linked. It never shows a page
   served by ARCADE. Flynn presses Touch ID, and the Secure Enclave key signs.
   Approval is only possible at the Mac (a phone path comes later).
3. `apply` checks the signature, plan id, expiry and single use, and that the
   value about to be sent matches the signed one, then calls HA. It reads
   the value back and records it.
4. The DISC device action records the payload, signature, safety-case hash
   and read-back. I/O TOWER gets an event.

**Honest note (Flynn accepts, 13:18):** the EG4 gear can't verify the
signature, so steps 3 and 4 run in GRID on ARCADE, where Claude is root.
Claude also holds HA admin and SA's shell. The gate makes every routine
EG4 change go through Flynn's press with a written, cited reason. It does
not stop a determined bypass. The log plugin flags any EG4 setting change
in HA's logbook with no matching signed approval in DISC, so a bypass would
be visible.

---

## 9. SSH CA, secrets and the GEM page

### 9.1 SSH certificates (D11): removed, kept as history

- **CA:** an OpenSSH user CA and host CA on ARCADE. Host certs avoid trust on
  first use.
- **Validity `-V -5m:+15m`.** Expiry is checked only at login, so running
  sessions and detached jobs carry on. The hub re-signs when fewer than 2
  minutes remain, before any new connection.
- **Connection reuse:** `ControlPersist` no longer than the cert's remaining
  life, and `ControlPath` per device and principal.
- **Principals and cert options:**

  | Principal | Options |
  |---|---|
  | `<device>-ops` | `force-command=<runner>`, `no-pty`, no forwarding, `source-address=<ARCADE>` |
  | `<device>-logs` | the same, with the log exporter as the forced command |
  | `<device>-shell` | `no-pty`, no forwarding, `source-address=<ARCADE>` |

- **Device side:** `TrustedUserCAKeys` and an `AuthorizedPrincipalsFile`, or
  `cert-authority,principals="…"` lines (HA add-on, probe). Flynn's account
  is never a CA principal.
- **Client:** **Suggestion:** the system `ssh` and `ssh-keygen`, driven from
  Rust (Q8).

### 9.2 The CA key and F-031: removed, kept as history

F-031 gives Claude full sudo, and no software design hides a key from root.

**Suggestion (Q6):**
- Put the CA key in a **non-exportable hardware security key** on ARCADE.
  Root can't copy it, but root **can use it directly** as a signing oracle.
- Limit that with principal pins, `source-address` and 15-minute validity.
- **Log every cert login off-box:** each device logs the serial and key id
  to a sink that ARCADE's root can't edit (the NUC or the Mac, written by a
  non-Claude account). An unknown serial raises an alert.

Device credentials (HA token, MQTT) are root-readable on ARCADE. That is
accepted under F-031, and rotation limits the damage.

### 9.3 Secrets store, masking, tools

- **Store:** `/var/lib/flynnos/secrets/`, mode 0700, owned by GRID's user.
  Values are encrypted with a key wrapped by the hardware key, and the store
  is left out of `export` and backups.
  - **Signer unplugged:** no new certs. After a restart without the key, the
    store stays sealed and every device door is closed.
  - **Recovery:** the wrapping key's recovery copy is kept offline by Flynn,
    or credentials are re-created from the devices.
- **Masker:**
  - inputs: live values, rotated-out values (kept for a set period),
    device-side secret lists (for example HA's `secrets.yaml` keys), and
    pattern and entropy detectors;
  - it masks **before** truncating;
  - it runs on `get`, `find`, `shell`, proxied results and log ingest.
- **Values never reach MCP.**
- **CLI:** `flynnos secrets list|show-meta|add|edit|rotate|remove` and
  `flynnos ca status|revoke|trust-bundle`. **`ca rotate` is owner-only**:
  local CLI plus FLYNN KEY.
- **MCP:** R3 rotation without Claude seeing the value.
- **GEM page "Keys and passwords":**
  - a reference page plus a form on loopback or the LAN only, never through
    `mcp.plotnode.io`;
  - it lists metadata, CA status, serials, trust and expiries;
  - entering or editing a value needs owner proof;
  - every action is recorded in DISC (metadata only) and I/O TOWER.

### 9.4 Break-glass

Flynn's own SSH key to each device lives in the Secure Enclave, with Touch ID
on every use. It is a plain authorized key, never a CA principal, and out of
reach of Claude's Mac account.

---

## 10. The central log plugin

- **Pull over SSH first:** the `-logs` principal, with a cursor per device
  (`journalctl -o json --after-cursor`, macOS `log show --style ndjson`). On
  HAOS: the Supervisor log endpoints with a cursor (probe), and
  `system_log`. No new listener on ARCADE.
- **Handling:** masked on arrival, marked untrusted, level floor, warn and up
  persist, retention per device. Push comes later if needed (F-007).
- **Off-box sink** for sshd cert logins (§9.2).
- **Alerts:**
  - an EG4 setting change with no signed approval (§8.3);
  - an automation writing outside its signed range;
  - unknown cert serials;
  - unexpected HA logins;
  - failed updates;
  - disk full.

---

## 11. Clients and scopes (D12, F-030)

- **Scopes:**
  - `devices:read`: registry and R0;
  - `devices:write`: R1–R3 and EG4 requests;
  - `devices:shell`: the `shell` tool.

  EG4 settings also need Flynn's press.
- **Built:** the three `devices:*` scopes are in the scope registry
  (`flynnos-auth`) and the hub checks them per op type. They are not in the
  full agent set; a client gets them only when its config lists them.
- **Deferred (#170):** *area* scopes (`<area>:read` / `<area>:write`, limited
  to one item kind or view) are in the registry and the config syntax but the
  kernel does not enforce them, so the config check refuses them until a
  client needs limited write.
- **Claude clients** (stdio over SSH, Claude remote, Claude Code) get all
  three. F-030 #4 preselects read-only for Claude Code's remote login, and
  D12 suggests full access when it's turned on (Q10).
- **Non-Claude clients** get `devices:read` with narrow logs: states and
  health, but no log lines, shell history or raw proxied results.

---

## 12. Probes before building (Claude can do these)

1. Does the EG4 Web Monitor integration support Flynn's two charge
   controllers? Which entities are writable? Does local-only mode work
   without cloud credentials?
2. Does HA accept a long-lived token on `/api/mcp`, and what is in the admin
   set? Can a token be rotated by API from start to finish?
3. Do the WebSocket admin commands and `supervisor/api` work with the
   `flynnos` token?
4. Does the SSH add-on accept `cert-authority,principals=…`?
5. Do the Supervisor log endpoints take a cursor?
6. Where are the manuals and spec sheets for the EG4 controllers and the
   batteries? Load them as assets, so safety cases can cite them.

---

## 13. Open questions for Flynn

**Status:** Flynn approved v3 as written (F-032 #4), which answers Round 1
(Q1 to Q5, the changes he made at 13:18). **Round 2 (Q6 to Q10) is still
open:** they are separate yes/no points (Claude's recommendation is yes on
each) that Flynn has not answered one by one. Q6 and Q8 touch work already
built in step 3 (the CA signer and the use of the system `ssh` and
`ssh-keygen`); Q7 and Q10 are about step 4 (the `shell` tool and its
scopes). They need his answers before step 4 starts.

### Round 1 (answered: approved with v3, F-032 #4)

1. **EG4 integration.** No official (core) HA integration for EG4 exists. Use
   the community EG4 Web Monitor (HACS) in **local-only** mode with no cloud
   login, so HA is the only path settings go through? This applies once the
   probe confirms it supports your two charge controllers. **Claude:** yes.
   *External AIs: not asked.*
2. **Automations that change EG4 settings.** Approve one with a single
   Touch ID press when it's created or edited, with the allowed value range
   signed, then let it run on its own (with an alert if it ever goes outside
   that range)? **Claude:** yes. *External AIs: not asked.*
3. **Solar Assistant's "Allow setting changes" stays off,** so routine EG4
   changes all go through the gated HA path, while Claude keeps full SA
   maintenance and shell? **Claude:** yes. *External AIs: not asked.*
4. **S.A.W.: no extra FlynnOS approval.** S.A.W. motion follows only the
   S.A.W. team's own HWS rules (their device checks and lit button), and
   FlynnOS adds nothing on top for now? **Claude:** yes, and revisit once
   FlynnOS and the S.A.W. share the engine (F-003). *External AIs: not
   asked.*
5. **Safety-case checks.** FlynnOS refuses an EG4 request before it reaches
   your Mac if a limit has no citation, the readings are over 5 minutes old,
   or the new value is outside a cited limit or HA's own min/max? **Claude:**
   yes. *External AIs: not asked.*

### Round 2 (open)

6. **CA key against Claude's sudo (conflicts with F-031).** Keep full sudo,
   put the CA key in a hardware security key, and log every cert login
   off-box? **Claude:** yes. *External AIs (v2 Q1): Grok, Gemini and
   ChatGPT yes. ChatGPT's caveat: root can use the key as a signing oracle,
   which is answered by principal pins, short validity, `source-address` and
   off-box logging.*
7. **One extra `shell` tool (conflicts with F-023 #1 and #5),** loaded on
   demand, with the setting you choose in the Claude app? **Claude:** yes.
   *External AIs (v2 Q2): all yes.*
8. Drive the system's own `ssh` and `ssh-keygen` instead of a Rust SSH
   library? **Claude:** yes. *Not asked.*
9. Keep HAOS host root (port 22222) off, and keep your own Touch ID
   break-glass key on each device outside the CA? **Claude:** yes. *Not
   asked.*
10. When Claude Code's remote login is turned on, preselect full device
    access (a small change to F-030 #4)? **Claude:** yes. *Not asked.*

Also needed, not yes/no:
- the S.A.W. team's agreement (CA trust, principals, NTP before sshd);
- the EG4 and battery manuals (probe 6);
- TLS for HA on the LAN;
- where the off-box login sink lives (the NUC or the Mac).

---

## 14. Build order (approved; steps 1 to 3 built)

1. **Built (#172).** `flynnos-devices` hub: registry, plugin trait, classes, per-op scopes,
   untrusted-data marking, the masker, and a fake device.
2. **Built (#178).** `device` op type in `plan`/`apply` through TRON, the DISC record kind,
   holds, R2 rate limits and the budget snapshot.
3. **Built (#184).** Secrets store, CLI and GEM page, then the CA signer, cert options and
   renewal, the off-box login sink, and `linux-host`.
4. The `shell` tool and `devices:*` scopes.
5. The HA plugin (native, MCP proxy, SSH), then Solar Assistant (full), the
   S.A.W. proxy, NUC and Macs.
6. The EG4 gate:
   - the safety-case type and checks;
   - the canonical payload with test vectors;
   - PORTAL's approval screen and the Secure Enclave key;
   - the read-back;
   - the "change with no approval" alert.
7. The log plugin.

Each step is its own PR, green before the next.
