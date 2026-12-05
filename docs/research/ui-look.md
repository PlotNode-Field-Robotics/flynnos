# FlynnOS UI look: research and three visual directions

Research only, dated 2026-12-05. Input: Joshua's words in `docs/source/2026-12-05-ui-1.md`. Every claim links to its source. The APCA numbers were computed locally with the APCA-W3 formula.

---

## 0. What plotnode.io actually is (the style Joshua likes)

plotnode.io is the Sawbones Labs / S.A.W. site, so it is also "the Sawbones site." Its only external link is the GitHub repo `rafe-walker/sawbones-labs`, and this session had no access to that repo. Everything below was pulled from the live HTML and CSS (`/_next/static/chunks/3h5icr2bwfmvv.css`) and from the OG image `plotnode.io/og/home.png`.

**Colour tokens** (CSS custom properties, verbatim):

| token | hex | role on the site | APCA Lc on `#07090C` |
|---|---|---|---|
| `--void` | `#07090C` | page background (theme-color) | n/a |
| `--deep` | `#050709` | deepest wells | n/a |
| `--panel` | `#0B1015` | cards and panels | n/a |
| `--graphite` | `#1E2C36` | **every 1px border** (18× `border:1px solid var(--graphite)`) | lines only |
| `--wire` | `#4A6676` | wires, dim strokes | 21 (lines only) |
| `--bone` | `#E8E4D8` | headline text | **90** |
| `--ink` / `--soft` | `#CFCABC` / `#C9C4B6` | body text | 74 |
| `--mu` / `--dim` | `#9DB0BA` / `#A3B5BF` | muted labels | 58 |
| `--phosphor` (`--fc`) | `#39E6F0` | primary accent: focus, links, glow | 79 |
| `--trace` | `#FFC247` | secondary accent: status dots, tags, roadmap | 76 |
| `--ember` | `#FF7A1A` | warm highlight (the orange trace line in the logo) | 52 |
| `--danger` | `#FF4D4D` | e-stop and danger | n/a |
| `--now-bg` | `#141A10` | "NOW" roadmap highlight | n/a |

**Type:** the display face is **Chakra Petch** (500/600/700), a squared techno face. Mono is **IBM Plex Mono**, used 26 times (the main UI voice). Sans is **IBM Plex Sans**. Labels are UPPERCASE with tracked letter-spacing: 1–3px, most often 2px.

**Motifs:**
- a **blueprint grid** at 5% phosphor (`linear-gradient(#39e6f00d 1px …)` on both axes);
- **CRT scanlines** (`repeating-linear-gradient(0deg,#00000029 0 1px,#0000 1px 3px)`);
- a soft phosphor **text glow** (`text-shadow:0 0 22px #39e6f040`);
- **inset underline bars** for the active tab (`box-shadow: inset 0 -3px 0 var(--phosphor)`);
- **dashed** borders for "example / not live";
- `●` status dots, `·` separators, `→`/`↗` arrows, bracketed provenance tags like `[measured]` and "AI guess";
- a terminal-transcript code block and numbered sections `01–07`;
- a **viewfinder corner-bracket logo** (cyan brackets around an orange trace);
- a thin cyan rule on the left edge of the OG image.

Motion is slow and quiet: `feed-idle` breathes opacity (.32 → .5) and SVG wires flow.

**Takeaway:** plotnode.io is already a "field instrument" terminal look:
- near-black background with graphite hairlines;
- warm bone text instead of pure white;
- one cold accent (phosphor cyan) and one warm accent (trace amber);
- grid and scanline texture at very low opacity.

FlynnOS's default should descend from it directly.

---

## 1. Visual language findings

**Rice palettes.** Catppuccin aims to be "the middle ground between low and high-contrast themes" ([catppuccin](https://github.com/catppuccin/catppuccin/blob/main/README.md)). Nord is "sixteen, carefully selected, dimmed pastel colors" ([nord](https://github.com/nordtheme/nord)). Tokyo Night "night" uses bg `#1a1b26` and fg `#c0caf5` ([tokyonight.org](https://tokyonight.org/palette/)). Rosé Pine's base is `#191724` ([rose-pine](https://github.com/rose-pine/rose-pine-palette)). Gruvbox, Everforest and Kanagawa share the pattern of warm, low-saturation backgrounds and off-white text. The lesson: a theme is a **named set of semantic roles**, which is why one palette can be ported to hundreds of apps.

**Phosphor, tastefully.** P1 green is about `#33FF33` and P3 amber about `#FFB000` ([phosphor notes](https://publish.obsidian.md/xybre/permalink/e397c38e-aa6f-45eb-831f-f02a3836abc4)). Raw `#FFB000` is only Lc 68 as body text. Soften body text to `#F2C46B` (Lc 75) and keep raw amber for accents. Green `#9FE8B0` reaches Lc 82. Scanlines and glow should be an optional motif at ≤15% opacity, as on plotnode.io.

**BBS / ANSI art.** ANSI art came from IBM Code Page 437 block glyphs and 16 colours. It was the look of BBS title screens and door games like LORD and TradeWars ([How-To Geek](https://www.howtogeek.com/781276/what-is-ansi-art-and-why-was-it-popular-in-the-1990s/)). 16colo.rs still archives new artpacks and notes "a (modest) revival" ([16colo.rs](https://16colo.rs/faq)). Use it for boot screens, empty states and man-page headers. Never use it in dense data views.

**Fonts.**
- IBM Plex Mono: plotnode.io's own mono, OFL.
- JetBrains Mono: tall x-height, "readable down to 11~12pt."
- Iosevka: narrow, with custom builds.
- Commit Mono: neutral and variable.
- Monaspace: "texture healing."
- Berkeley Mono: paid and retro, but can "feel heavy at small sizes."

Source: [font deep-dive](https://www.youngju.dev/blog/culture/2026-05-16-programming-fonts-2026-jetbrains-mono-monaspace-berkeley-mono-iosevka-geist-mono-deep-dive.en). Nerd Fonts ships a `SymbolsOnly` fallback font, so icons can be layered over *any* mono without a patched copy ([nerd-fonts](https://github.com/ryanoasis/nerd-fonts/)).

**Contrast for older eyes.** WCAG 2 "cannot be used for guidance designing 'dark mode'." APCA gives these levels:
- Lc 90 preferred for body text (≥14px).
- Lc 75 minimum for body text (≥18px).
- Lc 60 for other text.
- Lc 30 for disabled text.
- Large text in dark mode should stay "less than Lc 90," so no pure white.

Source: [WhyAPCA](https://github.com/Myndex/SAPC-APCA/blob/master/documentation/WhyAPCA.md). One theme author found that WCAG-passing terminal text was "still almost unreadable" ([dev.to](https://dev.to/palo_alto_ai/why-wcag-contrast-ratios-mislead-on-dark-terminals-3gan)). **Recommendation:**
- Gate every theme with a per-role APCA check in CI.
- Make text size a global setting (`⌘+`/`⌘-`/`⌘0` scale the whole cell grid) that sits outside themes, so every theme honours it.

---

## 2. Apps to steal from

| app | steal this |
|---|---|
| **btop** | Braille, block or tty graph modes ("braille offers the highest resolution"); a `rounded_corners` toggle; truecolor with a 256-colour fallback; optional `vim_keys` ([btop](https://raw.githubusercontent.com/aristocratos/btop/main/README.md)) |
| **Posting** | **Jump mode**: "Press a shortcut, type a label, and jump straight to any part of the interface." This is link-hinting for panes. Also a command palette and 37 themes ([posting](https://raw.githubusercontent.com/darrenburns/posting/main/README.md)) |
| **Harlequin** | Catalog, editor and results panes; F10 makes any pane full-screen ([harlequin.sh](https://harlequin.sh/)) |
| **Warp** | **Blocks**: "A Block groups commands and outputs into one atomic unit" ([warp](https://docs.warp.dev/terminal/blocks.md)). FlynnOS agent runs and ticket events should be blocks. |
| **Yazi** | Picks the image protocol automatically: kitty → iTerm2 → sixel → Überzug++ → Chafa ASCII ([yazi](https://yazi-rs.github.io/docs/image-preview)) |
| **Ratatui apps** | gitui, atuin, television, csvlens, mdfried ([showcase](https://ratatui.rs/showcase/apps)) |
| **Zed / GPUI** | A Rust GPU UI with one shader per primitive, targeting 120 FPS on Metal ([zed](https://zed.dev/blog/videogame)). This is the path to a terminal-styled GUI for the Mac. |
| **lazygit / k9s** | A key-legend footer: "The footer changes when focus or mode changes." Exactly one surface is focused, and focus is shown "without relying only on color" ([TUI patterns](https://coreyt.github.io/monospace-design-tui/patterns/)) |
| **Vimium / qutebrowser** | Link hints on every actionable thing, the model for Joshua's "special browser" ([vimium-c](https://github.com/gdh1995/vimium-c/wiki/Using-Link-Hints)) |
| **i3-gaps** | Inner and outer gaps, and "smart borders" that appear only when more than one window is open ([i3-gaps](https://github.com/Airblader/i3/blob/gaps-next/README.md)) |

**Pictures and PDFs:** Ghostty 1.4 (native macOS) "covers 100% of the published" kitty graphics spec, including animation ([Ghostty 1.4](https://ghostty.org/docs/install/release-notes/1-4-0)). A FlynnOS TUI running in Ghostty on Joshua's Mac can therefore show real pixels. Other terminals fall back down Yazi's chain, which ends in Chafa ASCII art.

---

## 3. Motion and feedback

**tachyonfx** is "an effects and animation library for Ratatui" with 50+ composable effects, such as `fade`, `dissolve`, `coalesce`, `sweep_in`, `slide_in` and `hsl_shift`. Its **DSL can "create effects from strings at runtime"** ([tachyonfx](https://github.com/junkdog/tachyonfx)). That makes **motion data inside a theme module**, not code.

Rules proposed for FlynnOS:
- Motion confirms a change and is never decoration. Each effect is ≤150ms, and all motion has an off switch (`motion = "none" | "subtle" | "full"`).
- **Pane open:** `sweep_in`, left to right, 120ms. **Pane close:** `dissolve`, 90ms.
- **Focus change:** the new pane's border does one `hsl_shift` pulse to the accent. Focus also gets corner brackets, so it never depends on colour alone.
- **Toast:** `slide_in` from the right inside the outer gap, holds 4s, then `fade_to` the background. Every toast is also written to a `:messages` log, so nothing is lost.
- **Boot / about screen:** `coalesce` an ANSI logo, the only "show-off" effect.
- **Idle live data:** an opacity breathe like plotnode.io's `feed-idle` (.32 → .5), only on "live" indicators.
- **Status bar:** segments in the style of vim's statusline. Left side: mode, then context (project · gate · ticket). Right side: alerts (`▲ blocked`, `⚠ warn`), agent activity, clock. The key-legend footer is a separate line that changes with focus.

---

## 4. Three directions

All three share one semantic token set, one keymap (`hjkl`, `gg/G`, `/`, `:`, `f` hint, `⌘K` palette, `space` leader with a which-key popup, `o` open file, `q` close) and the same layout engine. Only the theme module changes.

### Direction A: "FIELD KIT" (recommended default dark)

This is plotnode.io carried into a terminal, one to one: same tokens, same fonts, same hairlines.

- **Palette:**
  - background `#07090C`, pane `#0B1015`, selection well `#141A10`;
  - lines `#1E2C36`, dim lines `#4A6676`;
  - text `#E8E4D8` headings and selected row (Lc 90), `#CFCABC` body, `#9DB0BA` labels;
  - focus/link `#39E6F0`, attention/selection `#FFC247`;
  - warm `#FF7A1A`, danger `#FF4D4D`.
- **Body text:** body text is `#CFCABC`, which scores Lc 74. That is just under the Lc 75 minimum, so it needs the 18px minimum body size. A high-legibility variant uses `#E8E4D8` for all body text.
- **Fonts:** IBM Plex Mono for the grid. Chakra Petch only for the window title and section headers in the GUI shell. Labels are UPPERCASE and tracked.
- **Lines and spacing:** single 1-cell hairlines (`─│┌┐`) in graphite. Gaps are 1 cell inside and 2 cells outside, like i3-gaps. Smart borders: one pane means no border.
- **Motifs:**
  - focused pane gets cyan **viewfinder corners** `⌜⌝⌞⌟`;
  - `●` status dots, `·` separators, `→` flows;
  - `[measured]`/`[ai guess]` provenance tags;
  - a 5% blueprint grid in empty space;
  - scanlines are off by default.

```
 ⌜FLYNNOS⌝ · EVERYTHING APP        ● 3 OPEN · 1 BLOCKED                      12:04 MST

  ┌─ TICKETS · 14 ─────────────┐   ⌜─ T-142 ────────────────────────────────────────────⌝
  │ ● T-142  modular ui core → │   │ MODULAR UI CORE: PROVIDER + VIEWS                  │
  │   T-139  man pages 2027    │   │ ──────────────────────────────────────────────────  │
  │   T-137  theme module spec │   │ STATE  in progress   OWNER  claude   PROJ  flynnos   │
  │ ▲ T-131  kitty image view  │   │                                                    │
  │   T-128  link-hint layer   │   │ Core holds state; each view renders it. [decided]  │
  │   T-120  status segments   │   │                                                    │
  │                            │   │ FLOW                                               │
  │                            │   │   core ──→ provider ──┬──→ mac tui                 │
  │                            │   │                       ├──→ iphone                  │
  │                            │   │                       └──→ web                     │
  │                            │   │ ATTACHED  [a] wiring.pdf  [b] bench.jpg   o open   │
  └────────────────────────────┘   ⌞────────────────────────────────────────────────────⌟

  NORMAL │ everything-app › T-142                         ▲1  ⚠0  ◐ agent: idle   100%
  j/k move · ⏎ open · f hint · o open file · ⌘K command · space leader · ? help
```

### Direction B: "AMBER BBS" (80s/90s nostalgia theme)

This is the same layout as a 1992 BBS on a P3 amber monitor. It is single-hue with brightness steps, in the spirit of CP437.

- **Palette:**
  - background `#0D0A06`, pane `#15100A`;
  - lines `#5A4208`, dim lines `#B37A00` (lines only, Lc 37);
  - body `#F2C46B` (Lc 75), headings `#FFE2A8`;
  - accent `#FFB000`;
  - alert as reverse video (bg `#FFB000`, text `#0D0A06`).
- **Green P1 sibling:** body `#9FE8B0` (Lc 82), accent `#7DFFA0`, background `#050A07`.
- **Fonts:** a Plex Mono or Iosevka Term build, optionally with a CP437-style bitmap face for banners only.
- **Lines and spacing:** double lines `═║╔╗` for frames and single lines inside. Gaps are 1 cell. Section titles use `[ ]` bracket tabs.
- **Motifs:**
  - `░▒▓` shaded banners;
  - ANSI-art boot screen and empty states;
  - numbered menu hotkeys `[1]…[9]`;
  - a "node 1 · 14400 baud" status joke slot;
  - optional scanlines at 12% and glow at 25%;
  - `coalesce` boot effect.

```
 ▓▒░ F L Y N N O S ░▒▓   node 1 of 1 · tower gate · 14400 baud              [12:04]
╔═[ TICKETS ]══════════════════╗ ╔═[ T-142 · MODULAR UI CORE ]═════════════════════════╗
║>T-142 modular ui core        ║ ║ state..... in progress        owner..... claude     ║
║ T-139 man pages 2027         ║ ║ gate...... tower              opened.... 12-05      ║
║ T-137 theme module spec      ║ ║─────────────────────────────────────────────────────║
║!T-131 kitty image viewer     ║ ║ Core holds state; each view renders it.             ║
║ T-128 link-hint layer        ║ ║                                                     ║
║ T-120 status segments        ║ ║   core ──> provider ──+──> mac tui                  ║
║                              ║ ║                       +──> iphone                   ║
║ [1] mine [2] gate [3] all    ║ ║                       +──> web                      ║
╚══════════════════════════════╝ ╚═════════════════════════════════════════════════════╝
 [J/K] move  [ENTER] read  [F] hints  [O] open  [:] cmd  [?] help   msgs: 1 new  ▒▒▒▒░░
```

### Direction C: "NEON TILING" (r/unixporn riced theme)

This is an i3/Hyprland rice: floating rounded panes, generous gaps, a powerline-ish status bar and Nerd Font icons. It still uses plotnode's cyan and amber, set on indigo-black.

- **Palette:**
  - background `#0C0C14`, pane `#12121E`;
  - lines `#2A2A40`, focus border `#55E0FF`;
  - body `#D9D4C4` (Lc 80), muted `#8A8AA8` (Lc 41, metadata only);
  - accent 2 `#FFD75F` (Lc 85);
  - accent 3 `#FF5FD7` (Lc 51, badges only).
- **Fonts:** JetBrains Mono or Commit Mono, plus Nerd Font SymbolsOnly.
- **Lines and spacing:** rounded `╭╮╰╯` hairlines. Gaps are 1 cell inside and 3 cells outside. The bar is detached, with gaps around it.
- **Motifs:** icon-led headers, pill-shaped status segments, dim borders on unfocused panes, and `sweep_in` on open.

```
   ╭─ ☰ tickets ───────────────╮    ╭─ ◆ T-142 · modular ui core ─────────────────────╮
   │ ● T-142 modular ui core   │    │ ◐ in progress   ◉ claude   ⌂ tower              │
   │   T-139 man pages 2027    │    │                                                 │
   │   T-137 theme module      │    │ core ─→ provider ─┬─→ mac                       │
   │ ▲ T-131 kitty images      │    │                   ├─→ iphone                    │
   │   T-128 link hints        │    │                   └─→ web                       │
   │                           │    │ ╭──────────────╮                                │
   │                           │    │ │ bench.jpg    │ ← real pixels via kitty proto  │
   │                           │    │ │ ▒▒▓▓██▓▒░░   │   (o opens, q closes)          │
   │                           │    │ ╰──────────────╯                                │
   ╰───────────────────────────╯    ╰─────────────────────────────────────────────────╯

   ( NORMAL )( ⎇ everything-app › T-142 )              ( ▲1 )( ◐ agent idle )( 12:04 )
```

---

## 5. Themes as swappable modules (Arch-style)

The Arch rule is that the core ships only semantic tokens and a sane default, and everything else is an opt-in package.

1. **Core** (always present) defines the **token contract**:
   - backgrounds: `bg.void/pane/well`;
   - lines: `line.hair/dim/focus`;
   - text: `fg.head/body/label/disabled`;
   - accents: `accent.focus/attn/warm`;
   - states: `state.ok/warn/danger`;
   - provenance: `prov.measured/guess`.

   Core also owns layout, keymap and text scale. Views (Mac TUI, GPUI shell, phone, web) read tokens, never hex: Joshua's "UI core + view modules."
2. **A theme module** is a manifest with these sections:
   - `[palette]` maps tokens to hex, with optional `ansi16` and `ansi256` fallbacks, which btop shows is necessary;
   - `[borders]` picks a set: `thin`, `round`, `double`, `ascii` or `none`;
   - `[spacing]` sets inner and outer gaps and smart borders;
   - `[fonts]` gives a mono stack, an optional display face and the symbol fallback;
   - `[motifs]` toggles corners, grid, scanlines, glow, banners and ANSI art files;
   - `[motion]` holds tachyonfx DSL strings per event.
3. **Importers** map base16/base24, Catppuccin, Tokyo Night or Rosé Pine palettes onto FlynnOS roles, so hundreds of riced palettes come for free.
4. **The CI gate** (software repo, free Actions) fails any theme whose roles miss APCA:
   - `fg.body` ≥ Lc 75 (90 preferred);
   - `fg.label` ≥ 60;
   - `fg.disabled` ≥ 30;
   - `line.*` ≥ 15;
   - large text must not exceed Lc 90.

   That last check is why bone `#E8E4D8` is used rather than `#FFFFFF`.
5. **User overrides** sit on top: `text_scale`, `motion`, and per-token tweaks. Hot reload with `:theme <name>`, and preview themes with `⌘K → theme`.

**Recommendation:**
- Ship **Field Kit** as the default.
- Ship **Amber BBS**, with its Green P1 sibling, as the first optional module. It proves the module system and serves the nostalgia.
- Ship **Neon Tiling** as a third, community-style module.

All three must pass the APCA gate and honour `⌘+`/`⌘-`.

---

**Not verified or out of scope:** the Sawbones GitHub repo (no access in this session); exact Gruvbox, Everforest and Kanagawa hex values (not re-fetched); a specific Rust crate for kitty images inside Ratatui (not researched here, worth a follow-up ticket).
