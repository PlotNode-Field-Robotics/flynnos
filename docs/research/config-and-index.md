# FlynnOS: one environment file (config research, v0)

Status: **design only, nothing built** (UI build on hold, Joshua 2026-12-05 13:46).
Source: everything-app `docs/source/2026-12-05-ui-1.md` (13:46); fdoc `docs/design/ui.md` §6a.
Scope: config-file research only. The Index lens / landing view is not designed (see §3).
Date: 2026-12-05.

Ask: one NixOS-style file for the whole environment, with rollback.

---

## 1. What the prior art teaches (short)

| System | What we take |
|---|---|
| **NixOS** `configuration.nix` + `nixos-rebuild` ([wiki](https://wiki.nixos.org/wiki/Nixos-rebuild), [man](https://www.mankier.com/8/nixos-rebuild)) | One file is the truth. `switch` / `test` / `build` / `dry-activate` split "show me" from "do it". Every switch makes a **generation**, and `--rollback` goes back. |
| **Flakes** ([nix3-flake](https://man.archlinux.org/man/nix3-flake.1.en)) | A **lock file** pins exact inputs, so the same file means the same system. |
| **Home Manager / Guix System** ([Guix system](https://guix.gnu.org/manual/html_node/System-Configuration.html), [Guix home](https://guix.gnu.org/manual/en/html_node/Home-Configuration.html)) | The same model for the user layer; `guix system roll-back` and switching to any generation. |
| **Doom Emacs** `init.el` ([getting started](https://github.com/rohni/doom-emacs/blob/develop/docs/getting_started.org)) | A **module list with flags** (`(tickets +mcp)`) is the friendliest "Arch-style, add only what you want" surface. |
| **chezmoi** ([machine differences](https://chezmoi.io/user-guide/manage-machine-to-machine-differences)) | `diff` before `apply`; per-machine data; secrets come from a password manager, never the repo. |
| **Terraform** ([apply](https://developer.hashicorp.com/terraform/cli/commands/apply), [plan](https://developer.hashicorp.com/terraform/tutorials/cli/plan)) | A **saved plan**: apply exactly what was previewed, and refuse if the world changed since. |
| **Kubernetes** ([controllers](https://kubernetes.io/docs/concepts/architecture/controller/), [kubectl diff / dry-run](https://kubernetes.io/blog/2019/01/14/apiserver-dry-run-and-kubectl-diff/)) | Desired state + **reconcilers** that converge and report status; the server-side dry-run validates for real. |
| **Helix** ([remapping](https://docs.helix-editor.com/remapping.html)) | Keymaps as plain TOML tables per mode, with nested tables for key sequences. Ideal for our actions registry. |
| **Zellij** KDL layouts ([layouts](https://zellij.dev/documentation/layouts)), welcome screen ([docs](https://zellij.dev/documentation/welcome-screen-alias)) | Named layouts as a pane tree. |
| **WezTerm** Lua ([keys](https://wezterm.org/config/keys.html)), **Hyprland** ([keywords](https://wiki.hypr.land/Configuring/Start/)) | Hot reload; `source =` includes. |
| **agenix / sops-nix** ([comparison](https://wiki.nixos.org/wiki/Comparison_of_secret_managing_schemes), [agenix](https://github.com/ryantm/agenix)) | Secrets stay out of the readable config; the config holds only a *reference*. |

What we leave: full languages (Nix, Scheme, Elisp, Lua, Go templates) and network-fetched inputs. Config as a program can't be diffed, planned or safely edited by an AI.

### Format candidates

| Format | Typed / schema | Rust-native | Comments | Claude-friendly edit | Verdict |
|---|---|---|---|---|---|
| **TOML** + JSON Schema | via `schemars` + [taplo](https://docsearch.algolia.com/mcp/docs/repo/tamasfe/taplo) / [tombi](https://tombi-toml.github.io/tombi/docs/json-schema) LSP | yes (`toml`, [`toml_edit`](https://docs.rs/crate/toml_edit/latest) keeps comments and layout when editing) | yes | best: line diffs, everywhere in training data | **pick** |
| Nickel ([README](https://docs.rs/crate/nickel-lang-core/latest/source/README.md)) | contracts, gradual types, merge (CUE-inspired), stable since 1.0 | yes (Rust interpreter) | yes | good, but it is a language | runner-up; revisit if TOML overlays hurt |
| CUE ([validation](https://cuelang.org/docs/concept/how-cue-enables-data-validation/)), KCL ([intro](https://www.kcl-lang.io/docs/user_docs/getting-started/intro)) | strong | no (Go) | yes | ok | no: Go toolchain on a CM4 |
| Pkl ([rpkl](https://docs.rs/crate/rpkl/latest)) | strong | no: the Rust crate needs the `pkl` binary on PATH | yes | ok | no |
| Others: Dhall ([safety](https://github.com/dhall-lang/dhall-lang/wiki/Safety-guarantees)), KDL ([kdl-rs](https://github.com/kdl-org/kdl-rs)), RON ([ron](https://docs.rs/ron)), Lua | mixed | mixed | yes | weaker | no: weaker Rust support (Dhall), weak schema (KDL), odd syntax (RON), or a program, not data (Lua) |

**Why TOML wins for FlynnOS:**
- **Data, not a program,** so plan diffs are exact.
- **Already in use** in `flynnosd.toml`.
- **Rust structs are the one source** for the JSON Schema, the GEM pages and the MCP schema.
- **`toml_edit` keeps Joshua's comments** when Claude edits.

The logic Nix needs a language for (imports, per-device overrides, plugin options) is covered by a **small fixed merge model** (§4), not by code.

---

## 2. The design: `flynnos.toml`, the environment file

### 2.1 What it covers (and what it doesn't)

**In the environment file:**
- **plugins**, with versions and flags, Doom-style;
- **lenses**: which are on;
- **themes**: the active theme and user overrides;
- **connectors**: which are on, and *references* to their secrets;
- **layouts**: named pane trees;
- **keymaps**: per mode, bound to action ids;
- **text size** and fonts;
- **home time zone**, locale and the GEM language;
- **per-plugin option namespaces**, e.g. `[tickets]`. Each plugin declares its own options (like NixOS modules), and they exist only while the plugin is installed.

**Not in the file:** data (in the ledger), secrets (references only), and UI state such as recent lenses and scroll positions (ledgered as state).
- **The boot settings** (`data_dir`, store sync, health listen). These stay in the tiny `flynnosd.toml`, because they are needed *before* TRON is running and so can't be applied through TRON. ⚠ **Conflict:** `time_zone` lives in `flynnosd.toml` today. Proposal: move it to the environment file, with flynnosd.toml keeping it only as a boot fallback.

### 2.2 Where it lives (R1)
- **Joshua's real file is private** (`~/.config/flynnos/flynnos.toml`, optionally in a private git repo with no Actions). Every applied version is stored whole in DISC, the history of record.
- **The public repo holds only** the schema, fake-data examples and tests.
- **`flynnos.lock`** sits next to the file and pins each plugin, lens and theme to the exact signed bundle hash on the offline shelf (like `flake.lock`). `flynnos env update` refreshes it, and that change goes through the same plan.

### 2.3 `flynnos apply`: plan → apply via TRON → generation

```
flynnos.toml + imports + lock
   │ 1 parse        unknown key = error (as flynnosd today)
   │ 2 resolve      imports + device/shell overlays → ONE canonical resolved env (hashed)
   │ 3 validate     schema types · refs (lens/action/layout/theme exist & installed)
   │                · secret refs exist (existence only, never value) · no secret-looking
   │                  strings (D-093 secret-token rule) · theme APCA contrast · bundles on shelf
   │ 4 plan         diff resolved env vs current generation, grouped and plain-worded,
   │                each line tagged: LIVE | RESHELL | RESTART | NEEDS-YES
   │ 5 apply        one TRON command env.apply{plan_hash}; refused if the current
   │                generation moved since the plan (Terraform saved-plan rule)
   │ 6 ledger       event env.generation{n, parent, resolved_text, hash, author, why}
   │ 7 reconcile    per-area reconcilers converge (plugin host installs from the shelf,
   │                ui-core hot-reloads keys/layouts/theme), each reports ok | degraded
   ▼
generation N (current)
```

Example plan output:
```
$ flynnos plan
env gen 12 → 13 (author: claude, why: "raise text size")
  ~ ui.text_size          110% → 120%                                          LIVE
  + plugin knowledge@0.2  bundle sha256:4f1c…  (shelf ✓ sig ✓)                 NEEDS-YES
plan saved: 7b2e…  ·  apply with: flynnos apply 7b2e
```

**Commands:**

| Command | What it does |
|---|---|
| `flynnos env check` | Steps 1–3 only. |
| `flynnos plan` | Up to step 4; saves the plan. |
| `flynnos apply [plan]` | Steps 5–7. |
| `flynnos apply --try 120` | Like `nixos-rebuild test`, with a router-style deadman: unless confirmed (`flynnos keep`) within 120 s, it auto-reverts. Use it whenever applying over SSH or to ARCADE. |
| `flynnos gen list` / `flynnos gen show N` / `flynnos gen diff A B` | Inspect generations. |
| `flynnos rollback [N]` | Re-applies generation N's resolved text as a **new** generation (append-only, fits DISC). Any generation, not just the previous one, and it never deletes history. |
| `flynnos env show --resolved [--device arcade --shell iphone]` | Shows the final merged result, with which file and line set each value (like `nixos-option`). |

**Rollback never touches data.** Removing a plugin hides it; its records stay in the ledger. Reinstalling it, or rolling back, brings them back.

### 2.4 Secrets: references only
```toml
[connectors.github]
enabled = true
token = { secret = "github-token" }     # a name, never a value
```
- **Resolved per device:** the macOS Keychain on the Mac; on ARCADE an encrypted store bound to the box (agenix idea).
- **The validator checks** the reference exists and no string looks like a secret.
- **Values never enter the plan, the ledger or MCP output.**

### 2.5 Per-device and per-shell overrides
- **Device** = the machine running flynnosd: `mac` now, `arcade` later.
- **Shell** = how you are looking at it: `mac`, `ssh`, `web` or `iphone`.

**Fixed merge order:** base → imports (in order) → `[device.<name>]` → `[shell.<name>]`.
- Tables merge deeply. Scalars and lists replace.
- Setting the same key in two *base* files is an **error**, like NixOS's "defined multiple times". Overlays are the only place a value is allowed to be set twice.
- No conditionals, no templates, no computed values.

### 2.6 Modules and imports
- `imports = ["env/keys.toml", "env/layouts.toml"]`: relative paths only, with no URLs, no globs and no cycles. Each import is a partial file with the same schema.
- **A plugin is a module:**
  - `[plugins] tickets = { version = "0.3", flags = ["mcp"] }`.
  - Installing it adds its option namespace, its lenses, its actions and its GEM pack.
  - Removing it makes its namespace an error, so stale options can't linger silently.

### 2.7 Safe editing by Claude (MCP)

| Tool | What it does |
|---|---|
| `env.get` | Returns the file, a ~150-token schema card per section, and the current generation. |
| `env.plan{ops, why}` | `ops` are small path edits (`set ui.text_size 120`, `insert plugins.assets.flags 0 "x"`, `remove plugins.x`). Applied with `toml_edit`, so comments and order survive. Returns the plan above plus the text diff of the file. |
| `env.apply{plan_hash}` | Applies a saved plan. LIVE and RESHELL lines can be applied by Claude, with a receipt. Any NEEDS-YES line (plugin or connector install, new network or secret reference, keymap changes on destructive actions, removals) waits for Joshua's yes on screen. |

Claude never writes the file directly; every generation records author, why and MCP session.

### 2.8 Validation in CI (public repo, free Actions)
- **Schema drift:** the JSON Schema is generated from the Rust structs, and CI checks the generated copy matches the committed one.
- **Examples:** every `examples/env/*.toml` must check, plan against a test ledger, and match golden plan output.
- **Round-trip tests:** resolving is stable, and rollback reproduces a generation exactly.
- **GEM coverage:** an option without a page fails CI (§2.9).
- **Joshua's private file is never sent to CI.** `flynnos env check` runs locally, and on every apply.

### 2.9 GEM pages for every option
Section 5 (kinds and formats) holds `gem://env/5/ui.text_size` and so on. Each page is generated from the schema:
- type, default, allowed values, and LIVE / RESHELL / NEEDS-YES;
- devices and shells, examples, and the hand-written "why";
- **"current value, set by `env/ui.toml:4`, gen 13"**.

In the UI:
- `K` on any setting, or any line of a plan, opens its page;
- `:set text_size 120` in the palette makes a plan.

### 2.10 Runtime tweaks vs the file (⚠ conflict with ui.md)
ui.md says ⌘+/⌘- text size is "remembered per screen", while the declarative file says the file is the truth.

**Proposal:** quick tweaks (⌘+, pane resizes) apply live as **drift** (`◐ drift 2` in the status line); `:env save` turns drift into a plan, `:env reset` drops it. Per-screen zoom stays *state*.

---

## 3. Landing view / Index lens

Landing view / Index lens: not designed yet — waiting on the owner's description.

---

## 4. Example `flynnos.toml` (fake data, R1-safe)
```toml
# FlynnOS environment. `flynnos plan` to preview, `flynnos apply` to make it so.
schema = 1
imports = ["env/keys.toml"]

[home]
time_zone = "America/Phoenix"     # IANA; display only, stored times stay UTC
locale = "en-US"

[plugins]                         # Arch-style: only what you want
tickets   = { version = "0.3", flags = ["mcp"] }
assets    = { version = "0.1" }
projects  = { version = "0.1" }
knowledge = { version = "0.2" }
# saw     = { version = "0.1" }   # S.A.W., later

[ui]
theme = "field-kit"
text_size = 110                   # percent; ⌘+/⌘- drift until :env save
font = "IBM Plex Mono"
motion = "subtle"                 # off | subtle | full

[theme.overrides]
accent = "#39E6F0"

[layouts.desk]                    # pane tree, like a Zellij layout
split = "h"
panes = [
  { lens = "tickets.list",   size = "35%" },
  { lens = "tickets.detail" },
]

[connectors.github]
enabled = true
token = { secret = "github-token" }    # reference only; value lives in Keychain / ARCADE store

[tickets]                         # options declared by the tickets plugin
default_project = "flynnos"
id_prefix = "FT"

[device.arcade]                   # overlay: only on the home box
plugins.lora = { version = "0.1" }

[shell.iphone]                    # overlay: only when viewed from the phone
ui.text_size = 130
```
`env/keys.toml`:
```toml
[keys.normal]                     # Helix-style; values are action ids from the registry
"g t"     = "lens.open:tickets.list"
"C-s"     = "env.save"

[keys.normal.space.w]             # nested = which-key group
s = "pane.split_h"
v = "pane.split_v"
```

---

## 5. Questions for Joshua (yes/no)

External AI review hasn't been run on this doc yet. Their positions get added before the round goes out.

1. **The file is TOML: plain data, no code, with imports and device/shell overlays. Nickel is the fallback if overlays ever feel cramped.**
   Claude: **yes.** Nix-style power without a programming language means exact previews and safe AI edits.
2. **Every change goes plan → apply through TRON, and every apply is a ledgered generation. `flynnos rollback N` can go to *any* generation, and it adds a new one rather than erasing history.**
   Claude: **yes.**
3. **Claude may apply LIVE and RESHELL changes (layouts, text size, theme) with a receipt. Installs, connectors, secret references, removals and keymaps on destructive actions wait for your yes on screen.**
   Claude: **yes.** This is the line between taste and power.
4. **Quick tweaks (⌘+) count as "drift" until `:env save`, and per-screen zoom stays state.**
   ⚠ This changes ui.md's "remembered per screen". Claude: **yes.**
5. **The home time zone moves from `flynnosd.toml` into the environment file. `flynnosd.toml` keeps only boot settings (data dir, store, health port).**
   ⚠ This changes today's config. Claude: **yes.**
6. **Applying over SSH or to ARCADE uses `--try`: it auto-reverts unless you confirm within 2 minutes.**
   Claude: **yes.**
