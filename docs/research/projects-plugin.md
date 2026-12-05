# FlynnOS "Projects" plugin: research, 2026-12-05

Source: Joshua's words, everything-app `docs/source/2026-12-05-projects-1.md`. Read-only research; nothing committed.

**Related earlier words:** in `docs/source/2026-12-05-tickets-2.md` (line 30), Joshua said a project is "a larger item that can encompass multiple Epics and many tickets", and tickets have a "project link" field. This isn't a conflict, but the two have to fit together: the Projects plugin should own that Project item. Each project would then hold its tickets and epics plus its boards (the visual playground).

## 1. Best-in-class tools and how agents drive them (2025–2026)

| Tool | What makes it good | Agent access today | License |
|---|---|---|---|
| **tldraw** | Infinite canvas SDK, best-in-class feel | MCP App (Mar 2026, create/edit/delete shapes; canvas state goes back to the chat) https://tldraw.dev/blog/tldraw-mcp-app. The agent starter kit gives the model a screenshot, a "blurry" list of shapes in view, focused shapes, and off-screen *clusters* with counts, plus canvas lints https://tldraw.dev/starter-kits/agent | **Source-available.** The watermark can't be removed or the license key bypassed https://tldraw.dev/legal/tldraw-license. A paid Business license (no listed prices) or a free hobby license by application https://tldraw.dev/pricing |
| **Excalidraw** | Hand-drawn look, simple JSON, MIT | Official MCP App, Anthropic-verified, at `mcp.excalidraw.com`. Tools: `read_me`, `create_view`, `export_to_excalidraw`, `save_checkpoint`, `read_checkpoint`. It streams the drawing with camera control https://claude.com/connectors/excalidraw-app-demo , https://github.com/excalidraw/excalidraw-mcp | MIT |
| **draw.io** | Mature shapes; editable output | Official MCP App, tool server, Claude Code plugin. **Mermaid in, native editable diagram out**. It also accepts XML, CSV, PlantUML, and a quick "list of steps" that the server lays out, which it says is 3–4× faster https://github.com/jgraph/drawio-mcp , https://www.drawio.com/docs/manual/generate/drawio-mcp-server/ | Apache-2.0 |
| **Miro** | Team whiteboard | Official MCP (launched 2026-02-02) https://miro.com/newsroom/miro-launches-mcp-server-to-connect-visual-collaboration-with-ai-coding/ | SaaS |
| **FigJam** | Plan-on-board loop | `generate_diagram`, `get_figjam`, a "generate-project-plan" skill. The agent writes its plan to the board, people comment, and the agent reads the board back and builds https://www.figma.com/blog/figjam-your-coding-agents-whiteboard/ | SaaS, paid API after beta |
| **Heptabase** | Cards on whiteboards, mind maps | Official MCP at `api.heptabase.com/mcp`. It creates whiteboards, sections, connections and mind maps, and moves, aligns and recolours objects https://support.heptabase.com/en/articles/12679581 | SaaS |
| **Obsidian Canvas / JSON Canvas 1.0** | Tiny open spec: nodes `text/file/link/group` with x, y, w, h and colour; edges with sides, ends and label https://jsoncanvas.org/spec/1.0/ | Plain file, so any agent can write it | Open spec |
| **Penpot** | OSS design tool | MCP with 5 tools. The main one, `execute_code`, runs JS against the plugin API. Trade-off: a small schema against less predictable and less safe writes https://dev.to/creeta/penpots-mcp-server-runs-on-five-tools-figmas-uses-dozens-354e | MPL-2.0 |
| **xyflow/React Flow** | Node-graph UI library | None (UI library) | MIT |
| **Mermaid / D2 / Graphviz / Kroki** | Text in, picture out. LLMs write Mermaid fluently. D2's TALA layout went open source on 2026-09-07 https://d2lang.com/blog/tala-is-open-source/ | Any agent | Mermaid MIT; D2 + TALA MPL-2.0; Graphviz EPL; Kroki MIT |
| **Linear / Plane** | Projects → milestones → issues; initiatives roll up projects | Official MCPs | SaaS / AGPL |

**Patterns that work for agents:**
1. Agents write a **compact text form** (Mermaid, a list of steps, simplified shapes), and the server does layout (draw.io).
2. The model gets **a picture plus a cheap structured summary**: ids, bounds, text, clusters, lints (tldraw).
3. **Checkpoints** let agent and human take turns on the same board (Excalidraw).
4. **The board is the hand-off**: plan → review → read back → build (FigJam).

## 2. Hardware: what an AI can write as text and render on a server

- **Wokwi.** `diagram.json` is a list of parts (type, id, position, attrs) plus a list of connections; it covers ESP32, Pico and others. `wokwi-cli mcp` is an *experimental* MCP over stdio. It runs simulation, serial output and automated tests, and needs a `WOKWI_CLI_TOKEN` https://docs.wokwi.com/wokwi-ci/mcp-support. CLI is MIT; the simulator is a cloud service. **Best ESP32/breadboard fit.**
- **WireViz.** YAML for connectors and cables → Graphviz SVG/PNG plus a BOM. GPL-3.0, Python https://github.com/wireviz/WireViz. LLMs write it well. Run it as a subprocess only, so the GPL code never ships inside our crates.
- **Fritzing.** GUI-first, with a zipped XML format. Poor for agents; skip it except for import.
- **KiCad 10.** S-expression files, `kicad-cli` (ERC/DRC, SVG/PDF/Gerber export), IPC API. A dated field report on KiCad 10.0.4 with kicad-mcp-pro https://jlcpcb.com/blog/kicad-mcp-how-to-design-a-pcb-with-claude-code (Oct/Nov 2026) found:
  - reliable: schematic from netlist, ERC/DRC loops, silkscreen fixes;
  - unreliable: placement (parts stacked), no autorouter, a doubled batch, broken manufacturing output;
  - its lessons: read-only by default, a git sandbox, and check the netlist pin by pin. That matches our plan/apply idea.
- **atopile** (MIT, the `ato` language) and **tscircuit** (MIT, React/TSX). Code-first PCB with built-in autorouting. tscircuit ships an agent skill https://github.com/tscircuit/skill. Both are good "Claude writes the board" paths; both need Node or Python.
- **3D.**
  - **OpenSCAD** (GPL-2, CLI → STL/3MF/PNG).
  - **build123d/CadQuery** (Apache-2.0, OCCT → STEP/STL).
  - **Zoo** (text-to-CAD API, KCL language, Zookeeper agent, Feb 2026) https://zoo.dev/research/zookeeper.
  - The newest benchmark puts **Claude Code + Opus 5.5 first overall (61% mean reward) and 85% on drawing→CAD**. Two-step create-then-edit is still the hardest part https://arxiv.org/pdf/2611.02659.
  - Code-CAD plus a rendered preview the model can see is the reliable loop.

**What's reliable as text:** Mermaid, D2, WireViz YAML, Wokwi `diagram.json`, netlists, OpenSCAD and build123d. **Not reliable yet:** PCB placement and routing without an autorouter, and free-form freehand drawing.

## 3. Rust options

- **Mermaid without a browser:**
  - **merman** 0.12 (2026-12-04). Apache/MIT, pinned to Mermaid 12.4.1, 34 SVG families, PNG/PDF export, no JS. Its default ELK feature is EPL-2.0 https://docs.rs/crate/merman/latest.
  - **mmdr** (MIT, 23 types, claims 100–1400× faster than mermaid-cli; early-stage) https://github.com/1jehuang/mermaid-rs-renderer.
  - Either one replaces the headless-Chromium mermaid-cli, which would be a memory problem on the CM4.
- **Layout:**
  - `rust-sugiyama` and a `dagre` port for layered graphs;
  - **elk-rs**, a pure-Rust ELK port (EPL-2.0, 3 stars, so immature) https://github.com/openedges/elk-rs;
  - D2 is Go, so subprocess only.
- **SVG→PNG:** resvg/usvg (MIT/Apache). Small, pure Rust, so it fits the CM4. Typst/CeTZ is an option for printable design sheets.
- **Native canvas UIs:**
  - Vello 0.8. Masonry can now run on Vello CPU with no GPU. Vello Hybrid is "roughly beta"; nothing is called production-ready https://linebender.org/blog/tmil-25/.
  - egui + egui_graphs (MIT) is the most practical Rust node-graph UI, and it runs in WASM.
  - Makepad, Bevy and Iced are workable but heavier.
  - None matches tldraw or Excalidraw for whiteboard feel.
- **CRDTs:**
  - Loro (Rust, fastest, smallest: 15 MB versus Yjs 28 MB and Automerge 41 MB in one benchmark);
  - Automerge 3 (richest history);
  - Yrs (Rust port of Yjs)
  - https://www.pkgpulse.com/guides/yjs-vs-automerge-vs-loro-crdt-libraries-2026

**Canvas on a CRDT or on DISC plan/apply? DISC.** The writers are a few agents plus Joshua, not a crowd typing live. Each element gets a version and a patch. The MWS conflict rules (refuse a stale write and quote the current state) give agents exactly the feedback they need, and DISC's hash chain gives the audit trail. Small UI moves (dragging, nudging) commit as small idempotent ops. Add Loro later only if live co-editing with cursors becomes a want; its snapshots would checkpoint into DISC.

## 4. Build or adopt: recommendation

**Build our own data model and server in Rust, adopt text DSLs and their renderers, and don't adopt tldraw.**

1. **Data: `Board` = JSON Canvas 1.0 plus FlynnOS extensions.** A plain `.canvas` export always works (Obsidian opens it). Extensions:
   - a `ref` node that shows a ticket, asset, part, list item or knowledge-store item via the shared link graph;
   - a `diagram` node that holds a DSL source (`mermaid|d2|wireviz|wokwi|openscad|build123d|kicad|tscircuit`) plus the hash of its last render;
   - `sticky` and `shape` kinds;
   - typed edges using the core link kinds;
   - `frame` (JSON Canvas `group`) for sections, swimlanes and Now/Next/Later columns.
2. **Project item.** It owns epics and tickets (per tickets-2), its boards, its decisions (IBIS/ADR nodes) and its parts list (BOM rows linked to assets and datasheets).
3. **MCP.** Same core loop as tickets (`brief/find/get/plan/apply/show/history/undo`). Plus:
   - board ops (add, move, connect, group, re-layout);
   - `render(diagram|board, format=svg|png|mermaid|text)`;
   - `outline(board)`, which gives Claude a tldraw-style summary: ids, kind, text, bounds, off-screen clusters, lints such as overlaps, orphans and dead refs;
   - templates (`mindmap`, `affinity`, `morph_box`, `now_next_later`, `ibis`, `wiring`).
4. **Rendering on the server, in Rust:**
   - our own board→SVG renderer;
   - merman or mmdr for Mermaid;
   - rust-sugiyama for auto-layout;
   - resvg→PNG, so Claude Code and model vision get a picture.
   - **Outside tools run as sandboxed subprocess "render workers"** with timeouts and a job queue: D2, WireViz, OpenSCAD, build123d, kicad-cli, tscircuit. Light ones run on the CM4. KiCad and OCCT run on the Mac (stage 1) or on demand. No Chromium on the box.
5. **Interactive view: an MCP App plus the FlynnOS web view sharing one front end.** Pan and zoom over our SVG, drag nodes, add stickies, draw edges. Each gesture goes through app-only tools as `plan`/`apply`, never as a side channel. Write it ourselves, small, and ideally in Rust→WASM (egui or a DOM/SVG layer). **Excalidraw (MIT) can be embedded later as a "sketch" node for freehand drawing.**
   - **Why not tldraw:** the watermark and license key don't fit free/open public repos. The hobby license is by application and not open source. A Business license costs money.
   - **draw.io and Excalidraw connectors** stay useful *today* as Claude-side tools for one-off sketches. Nothing has to be built for that.
6. **Fit on a 2 GB CM4:**
   - The Rust core and renderers use a few MB per render, taking milliseconds.
   - The heavy pieces are OCCT, OpenSCAD CGAL/Manifold on big models, and KiCad. Put a single-flight queue around them, cap memory with cgroups, and allow offload.
   - Before running anything, check licenses with cargo-deny: **merman's ELK and elk-rs are EPL-2.0, which may not be on the allowlist**. GPL tools stay as subprocesses only.

## 5. Planning and brainstorming methods, and what works with LLM agents

- **Roadmaps:**
  - **Now/Next/Later** (Janna Bastow, ProdPad) https://www.prodpad.com/blog/invented-now-next-later-roadmap/ ;
  - outcome-based roadmaps https://www.prodpad.com/blog/outcome-based-roadmaps/.
  - Both fit the no-time-estimates rule: columns are horizons, cards are outcomes linked to epics and tickets.
- **Brainstorming:**
  - mind maps (a tree is easy for an LLM to emit);
  - affinity maps (Claude clusters stickies and names the groups);
  - morphological boxes (rows of parameters × options, e.g. MCU × radio × power × enclosure; Claude lists the combinations that hold together);
  - plus "what if" variant boards.
- **Design rationale:**
  - **IBIS** (issue → positions → pro/con arguments) https://en.wikipedia.org/wiki/Issue-based_information_system , and QOC;
  - **ADRs** (Nygard, MADR) https://adr.github.io/madr.
  - In one study, LLM-generated rationale reached only about 0.27 precision but about 0.63–0.72 recall, and about two-thirds of the extra arguments it raised were rated helpful https://arxiv.org/html/2504.20781v3.
  - So Claude should *propose* positions and arguments, and Joshua's choice gets recorded verbatim. That matches SO-1 and how `docs/decisions.md` already works.
- **Parts and BOMs:** a board node links to an asset or part, its datasheet, its supplier SKU and the ticket that buys it. The WireViz, tscircuit and atopile BOMs flow into the project parts list.
- **What makes these work with agents:**
  - structured nodes rather than pixels;
  - stable ids;
  - templates with named slots;
  - a render the model can look at;
  - lints;
  - every change previewed (plan) before it's committed.

## 6. Staged build plan

- **P0 (spec):**
  - Board schema (a JSON Canvas superset), Project item, link kinds, op set, MWS checklist;
  - a skill file;
  - five worked examples as tests: ESP32 breadboard, 3D-print bracket, plugin flowchart, Now/Next/Later, IBIS.
- **P1 (headless, Claude-first):**
  - DISC storage, plan/apply, `outline`;
  - board→SVG/PNG, Mermaid via merman or mmdr, auto-layout;
  - `.canvas` import and export.
  - Works in Claude Code with no UI.
- **P2 (hardware renderers):**
  - WireViz, Wokwi `diagram.json` (render plus optional simulation via wokwi-cli), OpenSCAD/build123d → STL/3MF + PNG previews, kicad-cli exports;
  - all as sandboxed workers, with offload to the Mac.
- **P3 (MCP App viewer):** read-only pan and zoom plus click-through to tickets and assets, in claude.ai, Desktop, iOS and Cowork.
- **P4 (editing):** drag, connect, sticky notes and templates in the MCP App and web view, all through plan/apply.
- **P5 (later):** an Excalidraw sketch node, Loro live co-editing if wanted, a tscircuit/atopile PCB path, and Zoo text-to-CAD as an optional cloud step.

## 7. Yes/no questions for Joshua

Recommendations below are Claude's. No external AI has been asked yet, so per R-process their positions are still to come.

1. **Should Projects own the "project" item that tickets link to,** so that one project holds its epics, tickets, boards, decisions and parts? *Recommend: yes.*
2. **Should boards use the open JSON Canvas format (the one Obsidian uses), extended for FlynnOS,** rather than a format of our own? *Recommend: yes.*
3. **Should we skip tldraw because of its watermark and license key,** and write our own small canvas, with Excalidraw (MIT) for freehand later? *Recommend: yes.* (This is a spec/design call.)
4. **Should the canvas sit on DISC plan/apply now,** with no live co-editing CRDT until you ask for live cursors? *Recommend: yes.*
5. **Should heavy CAD and PCB tools (KiCad, OpenSCAD, build123d) run as optional helpers on the Mac or on demand,** and never as always-on services on the 2 GB box? *Recommend: yes.*
6. **Is it OK to use cloud helpers that need an account or token (Wokwi simulation, Zoo text-to-CAD)** as optional extras? *Recommend: yes, as opt-in only, and never holding personal data.*
7. **Should EPL-2.0 (Eclipse) licensed Rust crates be allowed on the license allowlist** (for Mermaid's best layout engine)? *Recommend: no for now.* Use mmdr or merman without the ELK feature, and revisit if layouts look poor. (This is a rules question.)
