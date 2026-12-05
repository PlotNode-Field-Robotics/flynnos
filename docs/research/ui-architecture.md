# FlynnOS UI: architecture and Rust stack research (2026-12-05)

Input: Joshua's words, `docs/source/2026-12-05-ui-1.md`. This is research to riff on, not a decision push. D-175 says the human view gets its own discussion later, so the questions at the end are for when he's ready.

## 1. "A UI core that view modules build on"

**The pattern already exists. It's called "headless core plus shells".**

- **Crux (Red Badger), Apache-2.0.** The core is a side-effect-free Rust library. It defines `Event`, `Model`, `Effect` and `ViewModel`, joined by an Elm-style `update`. The core *asks* for side effects, such as fetching data, and the platform shell carries them out and hands the results back.
  - Shells: iOS/macOS SwiftUI through BoltFFI Swift bindings, Android Compose, and web via WASM (React/Leptos/Yew). Rust shells import the core directly.
  - Status: pre-1.0. It calls itself production-ready but warns of occasional breaking changes. https://github.com/redbadger/crux
- **Elm / TEA / MVU.** A pure `update(state, event)` makes new state and `view(state)` draws it. iced is built on it.
- **View-models.** The core outputs data ("12 tickets, item 3 selected, these actions"), never pixels. Each shell draws it its own way.
- **Server-driven UI (Airbnb's Ghost Platform).** The server sends the screen description. Thoughtworks' Radar (Apr 2026) rates it **Trial**. It warns against building a "god-protocol" and against "horrendous, overly configurable messes", and advises using it only for the dynamic parts of an app. https://www.thoughtworks.com/en-in/radar/techniques/server-driven-ui
- **Headless components (Radix, React Aria).** Behaviour (focus, keys) is separate from the look: the core owns keymap and focus, the shell owns drawing.

**What the FlynnOS UI core should expose.** It should be pure Rust, with no rendering and no I/O dependencies.

1. **Screens / layout tree.** Splits, tabs and stacks, with focus. Serializable, so a layout can be saved and restored, and a phone can show the same tree collapsed to one pane.
2. **Typed view-model nodes.** These come from a small, fixed vocabulary: `List`, `Table`, `Record`, `Text/Markdown`, `Log`, `Chart`, `Media{image|pdf|video, ref}`, `Prompt`, `Status`. The fixed vocabulary is what avoids the god-protocol.
3. **Actions registry.** Every action has an id, a label, a target node and a doc id. Hints, the command palette, which-key and man pages are all generated from this one list.
4. **Keymaps.** Modes are data (Normal, Hint, Command, Insert), and bindings map keys to action ids. The core resolves keys, so every shell behaves the same.
5. **Effects out.** "Query flynnosd", "open file blob", "subscribe to ledger topic". The shell or a client crate performs them. Data access goes through flynnosd's API (the same surface MCP uses), so the core never touches TRON directly.

**Recommended layering:**

```
L0  TRON kernel + ledger           (exists; single writer)
L1  flynnosd API / MCP (rmcp)      (Claude uses this; the UI is just another client)
L2  flynnos-ui-core                (TEA: Model/Event/update -> ViewModel + Actions + Keymap; no I/O)
L3  view modules ("lenses")        (tickets, solar, files, man... each adds view-model nodes + actions;
                                     packaged like plugins, so "bring what you want, leave the rest")
L4  shells                         mac-desktop (first) | terminal (SSH to ARCADE) | web (LAN) | iPhone
```

The view-model is serde-serializable. That way the web and iPhone shells can either embed the core (WASM, or a Swift binding as Crux does) or receive view-models from flynnosd over the LAN. That second option is server-driven UI, limited to the fixed vocabulary.

## 2. Is UI built in Rust? Yes, seriously, in 2026

### TUI: ratatui
- **ratatui 0.30** split into `ratatui-core` and `ratatui-widgets` plus backend crates, and gained `no_std`. Widget authors are told to depend on `ratatui-core`. https://ratatui.rs/highlights/v030/
- **The surrounding crates:**
  - **ratzilla 0.3.1** (Jun 2026, MIT/Apache) runs ratatui apps on the web via WASM, with a DOM backend and a WebGL2 backend. https://docs.rs/crate/ratzilla/0.3.1
  - **ratatui-wgpu 0.6** (Aug 2026) draws ratatui cells on the GPU, for desktop windows and the web. It has a `PostProcessor` shader hook, and its examples include a CRT effect. Known limits: the cursor isn't drawn, and output goes wrong past about 3,750 unique styled characters per draw. https://docs.rs/crate/ratatui-wgpu/0.5.0
  - **tachyonfx 0.25** (MIT) has 50+ shader-like effects (fades, dissolves, sweeps), a runtime effect DSL, and WASM support. https://docs.rs/crate/tachyonfx/0.25.1
  - **ratatui-image 11** draws images with Kitty, Sixel or iTerm2 graphics, falling back to Unicode halfblocks. https://docs.rs/crate/ratatui-image/11.0.2/source/README.md

### GPU GUIs

| Toolkit | Status (Dec 2026) | iOS | Licence | Fit for "terminal on steroids" |
|---|---|---|---|---|
| **GPUI** (Zed) + **gpui-kit** (Longbridge) | `gpui` crate 0.2.2, macOS/Linux; gpui-kit 0.7 has 75+ components, serializable dock layouts with nested splits, a code editor, Markdown, and powers Longbridge Pro | No | Apache-2.0 | Highest polish and best text. API follows Zed's needs, so expect churn. https://docs.rs/crate/gpui/latest, https://github.com/longbridge/gpui-component |
| **iced** | 0.14: reactive rendering, time-travel debugging, headless and E2E testing, hot reload | No | MIT | Elm-native, so it matches the core pattern. Has `iced_term` (alacritty_terminal based). https://docs.rs/crate/iced_term/latest |
| **egui** | 0.33/0.34, very large community (Rerun) | Weak | MIT/Apache | Fast to build with, but the immediate-mode look is hard to "rice". https://www.pistack.xyz/posts/2026-08-25-rust-gui-frameworks-egui-iced-slint-comparison/ |
| **Slint** | 1.17 (Jun 2026); has iOS docs (a Mac, Xcode and XcodeGen are needed) | Yes | GPLv3 / royalty-free / commercial | Declarative DSL. The licence choice matters. https://slint.dev/blog/slint-1.17-released, https://docs.slint.dev/latest/docs/slint/guide/platforms/mobile/ios/ |
| **Dioxus** | 0.7.10 (Jul 2026), 0.8 in alpha; iOS/Android build options, native Blitz renderer, hot-patching | Yes | MIT/Apache | React-like. Best if the iPhone and web views share one codebase. https://github.com/DioxusLabs/dioxus/releases |
| **Makepad** | Active; Metal on macOS; iOS/Android through `cargo-makepad` | Yes | MIT | Beautiful shaders, but a small community. https://github.com/makepad/makepad/ |

### Terminal emulators and embedding a real terminal grid
- **libghostty-vt 1.0** (6 Nov 2026, MIT) is a stable C ABI. It parses VT sequences and keeps screen and scrollback state, including Kitty graphics. Drawing and the PTY are left to the app.
  - Sources: https://www.oflight.co.jp/en/columns/libghostty-1-0-embeddable-terminal-library-2026 and https://mitchellh.com/writing/libghostty-is-coming
  - Rust bindings: `libghostty-vt` 0.2.2 (Sep 2026). Its handles are single-threaded. https://docs.rs/crate/libghostty-vt/0.2.0
- **alacritty_terminal** (Apache-2.0) is the other option. It already powers `iced_term` and `egui_term`.
- **WezTerm** (Rust, iTerm2 and Kitty images) and **Alacritty** (Rust, no images) work as host terminals. Alacritty can't show images in ratatui-image or yazi.

## 3. Graphics in a terminal-like UI
- **Protocol support** (from the yazi and ratatui-image matrices):
  - Kitty protocol: kitty ≥0.28 and **Ghostty**.
  - iTerm2 inline images: iTerm2, WezTerm, Warp, VS Code.
  - Sixel: foot, xterm, Windows Terminal.
  - Nothing: Alacritty and Konsole (Konsole has only Kitty's old protocol).
  - **Ghostty has said it will not support sixel.** It relies on the Kitty protocol instead. https://github.com/ghostty-org/ghostty/discussions/2496
  - Under tmux you need `allow-passthrough`, and the old Kitty protocol fails there. https://yazi-rs.github.io/docs/image-preview
- **Existing viewers:**
  - **tdf**: a Rust/ratatui PDF viewer, fast on huge PDFs, with search and hot reload. It is **AGPL-3.0**, so we can use it as a reference but shouldn't embed it. https://github.com/itsjunetime/tdf
  - termpdf.py (Kitty), yazi (previews), chafa and timg (character-art fallbacks).
- **Why a custom GPU "terminal-style" renderer wins.** In a terminal, pictures are escape-code guests. They depend on which terminal you use, they're sized to cells, they're fragile under tmux, and video is impractical. In our own window, images, PDF pages and video frames are just GPU textures placed in a cell-aligned region. That gives smooth zoom, real fonts, shader effects (CRT and glow for the 80s/BBS vibe), and none of the protocol limits, while it still *looks* like a terminal. The real-terminal shell then becomes a degraded mode (Kitty protocol, then halfblocks), which is fine for SSH into ARCADE.

## 4. Keyboard-first patterns
- **Modal keys (vim/helix).** Normal is for navigating, `:` opens command mode, `i` is insert, `Esc` always goes back. Helix's `space` menu shows the next keys in a popup, and which-key.nvim does the same for neovim. That popup is how modal UIs stay discoverable.
- **Link hints** (Vimium `f`, qutebrowser, Tridactyl). Press `f`, a short label appears on every clickable thing, and you type the label. Vimium-C can also filter by typing the link text. https://github.com/gdh1995/vimium-c/wiki/Using-Link-Hints
  - FlynnOS can do this *perfectly* because the core already lists every actionable node. Labels are computed in the core, not scraped from pixels, and every shell can show them, even the iPhone.
- **Command palette (Cmd-K / `:`).** Fuzzy search over the action registry, showing each action's key binding next to it. That teaches the shortcuts.
- **Tiling WMs (i3-gaps, sway, Hyprland).** A layout tree with 1-px borders, gaps, and a bright border on the focused pane. Keys move focus, split and resize, and the layout is saved as data.
- **Modern TUIs** (lazygit, k9s, btop, gitui, yazi): a bottom hint bar, `?` for the panel's full key list, numbered panes.
- **Man pages.** Every action, screen and keymap carries a doc id, so `?` or `K` on anything opens its man page in the in-app help viewer (P13). This lets the man-page design (asked for separately) grow straight from the action registry.

## 5. Recommendation for FlynnOS

**Stack:**
1. **`flynnos-ui-core`**: our own small TEA core *shaped like Crux*. It covers Model/Event/update, the ViewModel vocabulary, actions, keymaps, the layout tree and effects. We spike `crux_core` itself first. If it fits, we get its SwiftUI and WASM bindings for the iPhone and web later for free.
2. **Widgets written once on `ratatui-core`.**
3. **Mac shell v1: a native window drawing a ratatui cell grid on the GPU (wgpu/Metal), with a media layer** for images and PDFs as textures plus tachyonfx and shader effects.
   - The same widgets also run in a real terminal (Ghostty over SSH to ARCADE, with Kitty images) and in the browser (ratzilla). That's one widget codebase for three of the four surfaces.
4. **Later:** a terminal pane via libghostty-vt, and the iPhone via a Crux-style Swift shell or the LAN web view.

**Fallback:** if a cell grid feels too limiting, build the Mac shell on GPUI plus gpui-kit, fed by the same core. Only the shell changes.

**Trade-offs and risks:**
- **ratatui-wgpu is young** (the cursor and glyph-count limits above). We may need to fork it or write our own glyph-atlas renderer.
- **A cell grid caps typography.** No proportional fonts mid-pane. For the "terminal" look that's a feature.
- **GPUI** churns with Zed and has no iOS.
- **Slint and tdf** carry GPL or AGPL licence issues.
- **Crux** is pre-1.0.
- **The view-model vocabulary must stay small**, or it becomes a god-protocol.
- **Keep the UI core separate from the kernel core.** D-030 #3 says not to push work into core code; this is a separate crate, and lenses are add-ons.

**Prototype first:**
1. **Spike A:** the core plus one lens (the ticket list, which ties to D-175 #4). Render it three ways from the same core: ratatui in Ghostty, ratatui-wgpu in a Mac window, and ratzilla in a browser.
2. **Spike B:** in the Mac window, press `f` for hints, `:` for the palette, `space` for which-key, and open a PNG and a PDF page inline as textures, with a CRT post-process toggle.
3. **Spike C:** a timeboxed GPUI plus gpui-kit version of the same ticket lens, to compare the feel.

### Yes/no questions for Joshua (when he's ready)

| # | Question | Claude | External AIs |
|---|---|---|---|
| 1 | Build one shared "UI core" that only *describes* screens, actions and keys, with each device drawing it its own way? | Yes | Not yet asked |
| 2 | Make the Mac app its own window that *looks* like a terminal (so pictures, PDFs and effects work perfectly), with a plain-terminal version as a bonus? | Yes | Not yet asked |
| 3 | Write the screens once with ratatui so the same code runs in the Mac window, a real terminal, and a web page? | Yes | Not yet asked |
| 4 | Have vim-style keys, `f` hint labels, a `:`/Cmd-K palette and a which-key popup all come from one list of actions, each with its own man page? | Yes | Not yet asked |
| 5 | Run a quick side-by-side with GPUI (Zed's engine) before we commit? | Yes, timeboxed | Not yet asked |

No external AI has reviewed this yet. P9 says big items get external review, so it should go out before any decision is taken.
