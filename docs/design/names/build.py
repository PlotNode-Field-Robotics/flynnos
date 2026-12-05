import html, pathlib, sys
from playwright.sync_api import sync_playwright

OUT = pathlib.Path(sys.argv[1])

C = dict(bg="#07090C", pane="#0B1015", line="#1B232B", text="#E8E4D8", sub="#CFCABC",
         mute="#7E8A94", dim="#5E6A74", cyan="#39E6F0", amber="#FFC247", red="#FF4D4D")

STATUS = {"built": ("BUILT", C["cyan"]), "building": ("BUILDING NOW", C["amber"]),
          "planned": ("PLANNED", C["mute"]), "proposed": ("NAME PROPOSED", C["amber"])}

# name, plain title, status, code name, eli5, fits (list), neighbours (left, right), ascii mini
NAMES = [
 ("GRID", "the world everything runs in", "built", "gridd · today flynnosd, rename coming",
  "Think of the GRID as the city inside the computer. Every program in FlynnOS lives there. GRID starts them when the machine boots, keeps them running, restarts one if it falls over, and shuts everything down cleanly. It is the one program you install on a machine to turn it into a FlynnOS machine.",
  ["Runs on ARCADE and on your Mac.", "Hosts TRON, CLU, I/O TOWER, RECOGNIZER and the MCP door Claude uses.", "PORTAL screens talk to GRID; nothing talks to the record directly.", "Owns the one lock that stops two GRIDs sharing the same data."],
  ("ARCADE · Mac", "every other part"), "boot → gridd → [tron][clu][io tower][recognizer][mcp]"),
 ("TRON", "the single writer that guards the record", "built", "flynnos-tron (crate)",
  "TRON is the only program allowed to write in the record book. Everyone else, you included, Claude included, hands TRON a request. TRON checks it, writes it all at once or not at all, and hands back a receipt saying exactly what changed and how to undo it. One writer means nothing gets scribbled over by accident.",
  ["Every change from PORTAL, Claude (MCP) or a plugin goes through TRON.", "Asks CLU whether the change breaks a rule before writing.", "Writes into DISC; TRAIL reads it back out.", "Each receipt shows up in LIGHTCYCLE and I/O TOWER."],
  ("CLU · FLYNN KEY", "DISC"), "request → TRON ─ check ─ write all-or-nothing → receipt"),
 ("DISC", "the permanent record of every change", "built", "disc · disc-sha256 · disc-store-file",
  "In the film every program carries an identity disc that remembers everything it did. Ours is the same idea for the whole system: a diary where pages are only ever added, never torn out or changed. Each page is sealed to the one before it, so if anyone tampered with an old page the seal would break and we would know.",
  ["Only TRON writes to it.", "TRAIL reads it to build today's view of things.", "Backups copy it; it is what makes rollback and undo possible.", "Zero outside dependencies, so it can be checked and proven."],
  ("TRON", "TRAIL · backups"), "page 1 ─seal─ page 2 ─seal─ page 3 ─seal─ …"),
 ("TRAIL", "the views built from the record", "built", "trail (crate)",
  "DISC is a long diary of every change ever made, which is great for history but slow to read when you just want to know what a ticket looks like right now. TRAIL walks the diary and keeps a tidy, up-to-date picture: the trail a light cycle leaves behind shows where it has been and the shape it made. If the picture is ever lost, TRAIL redraws it from DISC. It also translates very old pages written in an older format, so history never needs rewriting.",
  ["Reads DISC; never writes to it.", "Feeds the ticket list, assets, links and everything PORTAL shows.", "Gives CLU and TRON the current state to check against.", "Can be thrown away and rebuilt at any time."],
  ("DISC", "PORTAL · CLU · MCP reads"), "DISC pages ──▶ TRAIL ──▶ 'FT-12 right now'"),
 ("CLU", "the rules layer", "building", "clu (crate) · was SARK/LASER",
  "CLU is the referee. Before TRON writes anything, CLU checks the rules: a ticket can't be in two places at once, you can always cancel something even if Claude has it claimed, and an agent changing one of your fields has to say why. CLU only stops new breakage. If something was already a bit wrong before, it won't block unrelated work.",
  ["Called by TRON, under the lock, for every change.", "Rules are data, each with a code and a GEM page that explains it.", "Uses FLYNN KEY to know when it is really you.", "Refusals show up in LIGHTCYCLE and I/O TOWER."],
  ("TRON", "GEM · I/O TOWER"), "change ─▶ CLU: rule ok? ─▶ yes: TRON writes · no: refused + why"),
 ("SENTRY", "who may do what, and who did what", "proposed", "sentry · was USER RIGHTS (name not yet approved)",
  "SENTRY is the guard at the door with a clipboard. It knows who is asking (you, Claude, a plugin), what each one is allowed to do, and stamps every change with who made it, when, and why. Later you can ask 'who changed this and why?' and get a straight answer.",
  ["Checked by TRON alongside CLU.", "Its stamps are stored in DISC with every change.", "FLYNN KEY proves when a request is really Flynn.", "Feeds the audit side of I/O TOWER."],
  ("TRON · CLU", "DISC · I/O TOWER"), "who? ─▶ allowed? ─▶ stamp(who, when, why)"),
 ("FLYNN KEY", "proof that it's really you", "planned", "flynn-key (crate) · Touch ID first",
  "Some things only Flynn should be able to do: approve a risky change, hand out permissions, wipe something for good. FLYNN KEY is how FlynnOS knows it's really you: a press on the Mac's fingerprint reader today, your iPhone passkey later, and one day the physical button on the S.A.W. box. Claude can never fake it, and it never travels through MCP.",
  ["CLU and SENTRY ask FLYNN KEY before owner-only actions.", "Prompts appear in PORTAL, not in Claude's chat.", "Every use is stamped in DISC.", "Lives on the device you're touching."],
  ("PORTAL (Touch ID)", "CLU · SENTRY"), "risky change ─▶ 'touch to approve' ─▶ ✓ Flynn"),
 ("I/O TOWER", "logging, audit and the log feed", "building", "iotower (crate)",
  "In the film, the I/O Tower is where messages pass between the Grid and the outside world. Ours is where every message goes: from ARCADE's hardware, GRID, TRON, plugins, USB plug-ins and radios. I/O TOWER cleans the stream (repeats become ×N, noisy sources are capped with a visible note) and keeps the important lines. You read it in the Logs panel; Claude reads the same feed over MCP.",
  ["Fed by GRID, TRON, CLU, RECOGNIZER, plugins and devices.", "Powers the Logs panel (tabs per source) in PORTAL.", "Claude: logs.tail and logs.summary tools.", "The audit half keeps a lasting record of who did what (with SENTRY)."],
  ("every part", "PORTAL · Claude"), "sources ═╦═▶ dedupe ─▶ cap ─▶ feed (you + Claude)"),
 ("RECOGNIZER", "watches ARCADE's health", "building", "recognizer (crate)",
  "Recognizers patrol the Grid looking for trouble. Ours keeps an eye on the machine: CPU, memory, disk, temperature, the Pi's power warnings, failed services, pending updates, attached devices and backups. It notices problems early and reports them, so the System panel always shows the truth.",
  ["Runs inside GRID on ARCADE (and a smaller set on the Mac).", "Shows in the System · ARCADE panel.", "Sends warnings to I/O TOWER.", "Claude: system.status tool. A fake RECOGNIZER feeds CI tests."],
  ("ARCADE hardware", "PORTAL · I/O TOWER · Claude"), "cpu ram disk temp power devices ─▶ ✓ / ▲ / ✗"),
 ("PORTAL", "how you enter the Grid", "building", "portal (crate) · Mac app first",
  "PORTAL is the doorway you look through: the Mac app first, then a terminal over SSH, a web page on your home network, and the iPhone. It draws the screens you approved (the load screen, the four panels, the pop-up terminal) and is fully driven from the keyboard. PORTAL never changes anything itself; it asks TRON like everyone else.",
  ["Built on the shared UI core: one set of keys, ⌘K, f hints, GEM help.", "Shows RECOGNIZER, LIGHTCYCLE, tickets and I/O TOWER.", "Owner prompts from FLYNN KEY appear here.", "Settings come from flynnos.toml."],
  ("Flynn", "GRID · TRON"), "ENTER THE GRID ─▶ [system][lightcycle][tickets][logs]"),
 ("LIGHTCYCLE", "Claude's tool use, live", "building", "lightcycle (crate)",
  "When Claude works, LIGHTCYCLE draws it. Claude sits in the middle; the tools it uses light up as it goes, with trails fading behind like a light cycle. Done is a solid line with ✓, running is dashed with ◐, failed is dotted with ✗. Full screen shows the whole path and a replay of every step, including the plan before it runs.",
  ["Fed by the MCP server inside GRID.", "Small panel on the main view; full screen on m.", "Uses TRON receipts and plans; replays from DISC.", "Failures also go to I/O TOWER."],
  ("Claude (MCP)", "PORTAL"), "CLAUDE ━✓━ tickets ╍◐╍ apply ┄✗┄ assets"),
 ("DEREZ", "the breaker that tests everything", "built", "derez · today flynnos-junk, rename coming",
  "To derez a program is to break it apart. DEREZ makes junk on purpose: broken files, garbage records, floods of nonsense, and throws them at FlynnOS to see what cracks. It's how we find weak spots before real life does. It only ever runs in tests, never on your real data.",
  ["Feeds fuzz tests and the Smoke Runner bots on free GitHub Actions.", "Attacks DISC, TRON, MCP and I/O TOWER inputs.", "Anything it breaks becomes a test that stays forever.", "Never touches ARCADE's real record."],
  ("CI · Smoke Runner", "every input"), "junk ▓▒░ ─▶ FlynnOS ─▶ still standing?"),
 ("OUTLANDS", "radios and mesh out in the field", "planned", "outlands (crate) · stage 8",
  "The Outlands are the wild country beyond the city. Ours is everything out past the house: LoRa and Meshtastic radios in the trucks, ESP32 sensors, BLE tags. OUTLANDS listens to them, decodes what they say (where a truck is, a temperature, a battery level) and brings it home as readings on your assets.",
  ["Radios plug into ARCADE; RECOGNIZER sees them attach.", "Readings become changes through TRON (location, meters).", "Signal and errors go to I/O TOWER.", "Shows on assets and the System panel's devices list."],
  ("radios · sensors", "TRON · assets"), "truck ))) LoRa ─▶ OUTLANDS ─▶ 'truck-2 at the barn'"),
 ("ARCADE", "the box that runs it all", "built", "Raspberry Pi CM4-class, Pi OS (name kept)",
  "Flynn's Arcade is where the way into the Grid was hidden. Ours is the small computer at home that runs FlynnOS all the time. GRID runs on it, the record lives on it, the radios plug into it, and the Mac and iPhone connect to it.",
  ["Runs GRID, TRON, DISC, I/O TOWER, RECOGNIZER.", "Radios and USB devices attach here (OUTLANDS).", "Maintained with the arcade toolkit, by you or Claude.", "Mirrored by a virtual ARCADE twin in CI."],
  ("home network", "everything"), "arcade ❯ arcade status"),
 ("GEM", "the help pages", "planned", "GEM pages (name kept)",
  "In the film, Gem is the guide who shows Sam around. GEM is FlynnOS's built-in guide: a page for every command, key, setting and rule, written for people (and readable by Claude too). Press ? anywhere and GEM explains what you're looking at.",
  ["Every action, rule (CLU) and config option links to a GEM page.", "Shown in PORTAL with ? ; Claude reads the same pages over MCP.", "Generated and tested in CI so they never go stale.", "Replaces man pages."],
  ("every part", "Flynn · Claude"), "? ─▶ GEM: what this is, how to use it"),
]

def esc(s): return html.escape(s)

CSS = f"""
@page {{ size: 11in 8.5in; margin: 0 }}
* {{ box-sizing: border-box }}
body {{ margin:0; background:{C['bg']}; color:{C['text']}; font-family:'IBM Plex Mono',monospace; }}
.page {{ width:11in; height:8.5in; position:relative; overflow:hidden; page-break-after:always; padding:0.55in 0.65in;
  background:{C['bg']}; background-image:linear-gradient(#0E141A 1px,transparent 1px),linear-gradient(90deg,#0E141A 1px,transparent 1px); background-size:24px 24px; }}
.top {{ display:flex; justify-content:space-between; font-size:10px; color:{C['dim']}; letter-spacing:2px; border-bottom:1px solid {C['line']}; padding-bottom:8px }}
.brand {{ font-family:'Chakra Petch',sans-serif; color:{C['cyan']}; font-weight:700; letter-spacing:3px }}
.name {{ font-family:'Chakra Petch',sans-serif; font-weight:700; font-size:64px; letter-spacing:6px; color:{C['cyan']}; margin:26px 0 0; text-shadow:0 0 8px rgba(57,230,240,.55),0 0 26px rgba(57,230,240,.25) }}
.plain {{ font-size:16px; color:{C['sub']}; margin:4px 0 0 }}
.meta {{ display:flex; gap:18px; margin-top:12px; font-size:11px; color:{C['mute']} }}
.pill {{ border:1px solid; padding:2px 8px; letter-spacing:2px; font-size:10px }}
.grid2 {{ display:grid; grid-template-columns:1.25fr 1fr; gap:22px; margin-top:22px }}
.box {{ background:{C['pane']}; border:1px solid {C['line']}; padding:16px 18px; position:relative }}
.box.focus {{ border-color:{C['cyan']} }}
.box h3 {{ margin:0 0 10px; font-family:'Chakra Petch',sans-serif; font-size:12px; letter-spacing:3px; color:{C['cyan']}; font-weight:600 }}
.eli5 {{ font-size:14px; line-height:1.6; color:{C['text']} }}
ul {{ margin:0; padding-left:0; list-style:none }} li {{ font-size:12.5px; line-height:1.5; margin-bottom:7px; padding-left:16px; position:relative; color:{C['sub']} }}
li:before {{ content:'→'; position:absolute; left:0; color:{C['amber']} }}
.flow {{ display:flex; align-items:center; gap:10px; margin-top:14px; font-size:11px }}
.node {{ border:1px solid {C['line']}; padding:6px 10px; color:{C['mute']} }}
.node.me {{ border-color:{C['cyan']}; color:{C['cyan']}; font-weight:600 }}
.arrow {{ color:{C['amber']} }}
.mini {{ margin-top:18px; font-size:12px; color:{C['cyan']}; background:#05080B; border:1px dashed {C['line']}; padding:10px 14px; white-space:pre }}
.corner {{ position:absolute; width:14px; height:14px; border-color:{C['cyan']}; border-style:solid }}
.foot {{ position:absolute; bottom:0.35in; left:0.65in; right:0.65in; display:flex; justify-content:space-between; font-size:9.5px; color:{C['dim']}; letter-spacing:2px }}
"""

def corners():
    return ('<div class="corner" style="top:-1px;left:-1px;border-width:2px 0 0 2px"></div>'
            '<div class="corner" style="top:-1px;right:-1px;border-width:2px 2px 0 0"></div>'
            '<div class="corner" style="bottom:-1px;left:-1px;border-width:0 0 2px 2px"></div>'
            '<div class="corner" style="bottom:-1px;right:-1px;border-width:0 2px 2px 0"></div>')

def page_for(i, n):
    name, plain, st, code, eli5, fits, (left, right), mini = n
    lab, col = STATUS[st]
    lis = "".join(f"<li>{esc(f)}</li>" for f in fits)
    return f"""<div class="page">
<div class="top"><span class="brand">⌜FLYNNOS⌟</span><span>THE NAMES OF THE GRID · {i:02d} / {len(NAMES):02d}</span></div>
<div class="name">{esc(name)}</div>
<div class="plain">{esc(plain)}</div>
<div class="meta"><span class="pill" style="color:{col};border-color:{col}">● {lab}</span><span>code: {esc(code)}</span></div>
<div class="grid2">
<div class="box focus">{corners()}<h3>ELI5</h3><div class="eli5">{esc(eli5)}</div>
<div class="mini">{esc(mini)}</div></div>
<div class="box"><h3>HOW IT FITS</h3><ul>{lis}</ul>
<div class="flow"><span class="node">{esc(left)}</span><span class="arrow">──▶</span><span class="node me">{esc(name)}</span><span class="arrow">──▶</span><span class="node">{esc(right)}</span></div></div>
</div>
<div class="foot"><span>PLOTNODE FIELD ROBOTICS</span><span>END OF LINE</span><span>2026-12-05 · names approved by Flynn</span></div>
</div>"""

def b(label, sub="", col=None, extra=""):
    col = col or C['line']
    return f'<div style="border:1px solid {col};background:{C["pane"]};padding:7px 10px;{extra}"><div style="font-family:Chakra Petch;font-weight:700;letter-spacing:2px;color:{C["cyan"] if col!=C["line"] else C["text"]};font-size:13px">{esc(label)}</div><div style="font-size:10px;color:{C["mute"]};margin-top:2px">{esc(sub)}</div></div>'

LAYOUT = f"""<div class="page">
<div class="top"><span class="brand">⌜FLYNNOS⌟</span><span>FULL SYSTEM LAYOUT</span></div>
<div style="font-family:Chakra Petch;font-weight:700;font-size:30px;letter-spacing:5px;color:{C['cyan']};margin:14px 0 12px;text-shadow:0 0 10px rgba(57,230,240,.4)">HOW THE GRID FITS TOGETHER</div>
<div style="display:grid;grid-template-columns:150px minmax(0,1fr) 170px;gap:12px;font-size:11px">

<div style="display:flex;flex-direction:column;gap:10px">
<div style="color:{C['dim']};letter-spacing:2px;font-size:9px">SIDE SYSTEMS</div>
{b('GEM','help pages for everything')}
{b('DEREZ','breaks things in tests · CI')}
{b('flynnos.toml','one config file · generations')}
</div>

<div style="display:flex;flex-direction:column;gap:8px">
<div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">{b('FLYNN','you · Touch ID = FLYNN KEY',C['amber'])}{b('CLAUDE','agent · talks over MCP',C['amber'])}</div>
<div style="text-align:center;color:{C['amber']}">▼ screens & keys &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp; ▼ MCP tools</div>
<div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">{b('PORTAL','Mac app · SSH · web · iPhone',C['cyan'])}{b('MCP door','tool calls · plan → apply',C['cyan'])}</div>
<div style="border:1px solid {C['cyan']};padding:10px;position:relative;background:rgba(57,230,240,0.03)">
<div style="font-family:Chakra Petch;font-weight:700;letter-spacing:3px;color:{C['cyan']};font-size:12px;margin-bottom:8px">GRID · gridd · runs on ARCADE and the Mac</div>
<div style="display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:8px;margin-bottom:8px">{b('tickets','plugin')}{b('assets','plugin')}{b('projects','plugin')}{b('knowledge','plugin')}</div>
<div style="text-align:center;color:{C['amber']};margin-bottom:6px">▼ every change is a request</div>
<div style="display:grid;grid-template-columns:1fr 1fr 1fr;gap:8px;margin-bottom:6px">{b('CLU','rules: no new breakage',C['cyan'])}{b('SENTRY*','who may · who did',C['cyan'])}{b('FLYNN KEY','is it really Flynn?',C['cyan'])}</div>
<div style="text-align:center;color:{C['amber']};margin-bottom:6px">▼ checked</div>
{b('TRON','the only writer · all-or-nothing · receipts + undo',C['cyan'],'text-align:center')}
<div style="text-align:center;color:{C['amber']};margin:6px 0">▼ writes &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp; ▲ reads</div>
<div style="display:grid;grid-template-columns:1fr 1fr;gap:8px">{b('DISC','sealed record of every change',C['cyan'])}{b('TRAIL','today\'s view, rebuilt from DISC',C['cyan'])}</div>
</div>
<div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">{b('ARCADE','the box at home · Pi OS')}{b('OUTLANDS','LoRa · Meshtastic · ESP32 · BLE')}</div>
</div>

<div style="display:flex;flex-direction:column;gap:10px">
<div style="color:{C['dim']};letter-spacing:2px;font-size:9px">WATCHERS (feed PORTAL + Claude)</div>
{b('LIGHTCYCLE','Claude\'s tool use, live',C['cyan'])}
{b('I/O TOWER','logs · audit · one feed',C['cyan'])}
{b('RECOGNIZER','ARCADE health',C['cyan'])}
<div style="color:{C['mute']};font-size:10px;line-height:1.5;margin-top:4px">They read from everything and change nothing. TRON is the only way in.</div>
</div>
</div>
<div class="foot"><span>* SENTRY: name proposed, not yet approved</span><span>END OF LINE</span><span>2026-12-05</span></div>
</div>"""

BIG = """███████╗██╗  ██╗   ██╗███╗   ██╗███╗   ██╗     ██████╗ ███████╗
██╔════╝██║  ╚██╗ ██╔╝████╗  ██║████╗  ██║    ██╔═══██╗██╔════╝
█████╗  ██║   ╚████╔╝ ██╔██╗ ██║██╔██╗ ██║    ██║   ██║███████╗
██╔══╝  ██║    ╚██╔╝  ██║╚██╗██║██║╚██╗██║    ██║   ██║╚════██║
██║     ███████╗██║   ██║ ╚████║██║ ╚████║    ╚██████╔╝███████║
╚═╝     ╚══════╝╚═╝   ╚═╝  ╚═══╝╚═╝  ╚═══╝     ╚═════╝ ╚══════╝"""

toc = "".join(f'<div style="display:flex;gap:10px"><span style="color:{C["dim"]}">{i+1:02d}</span><span style="color:{C["cyan"]};font-family:Chakra Petch;font-weight:700;letter-spacing:2px;width:130px">{esc(n[0])}</span><span style="color:{C["mute"]}">{esc(n[1])}</span></div>' for i,n in enumerate(NAMES))
COVER = f"""<div class="page" style="display:flex;flex-direction:column;align-items:center;justify-content:center;gap:18px;background-image:radial-gradient(ellipse at 50% 115%,rgba(57,230,240,.2),transparent 60%),linear-gradient(rgba(57,230,240,.07) 1px,transparent 1px),linear-gradient(90deg,rgba(57,230,240,.07) 1px,transparent 1px);background-size:100% 100%,48px 48px,48px 48px">
<pre style="margin:0;font-weight:700;font-size:15px;line-height:1.05;color:{C['cyan']};text-shadow:0 0 6px #39E6F0,0 0 18px rgba(57,230,240,.6)">{BIG}</pre>
<div style="width:520px;height:2px;background:linear-gradient(90deg,transparent,#39E6F0,#FFC247,#39E6F0,transparent)"></div>
<div style="font-family:Chakra Petch;letter-spacing:8px;color:{C['amber']};font-size:16px">THE NAMES OF THE GRID</div>
<div style="font-size:12px;color:{C['mute']}">what each part does, explained simply, and how it all fits together</div>
<div style="display:grid;grid-template-columns:1fr 1fr;gap:4px 40px;font-size:11px;margin-top:14px">{toc}<div style="display:flex;gap:10px"><span style="color:{C['dim']}">··</span><span style="color:{C['amber']};font-family:Chakra Petch;font-weight:700;letter-spacing:2px;width:130px">LAYOUT</span><span style="color:{C['mute']}">the whole system on one page</span></div></div>
<div class="foot"><span>PLOTNODE FIELD ROBOTICS</span><span>FOR FLYNN</span><span>2026-12-05</span></div>
</div>"""

doc = f"""<!doctype html><html><head><meta charset="utf-8">
<link href="https://fonts.googleapis.com/css2?family=IBM+Plex+Mono:wght@400;500;600;700&family=Chakra+Petch:wght@500;600;700&display=swap" rel="stylesheet">
<style>{CSS}</style></head><body>{COVER}{LAYOUT}{''.join(page_for(i+1,n) for i,n in enumerate(NAMES))}</body></html>"""
(OUT.parent/"names.html").write_text(doc)
with sync_playwright() as p:
    br = p.chromium.launch(executable_path="/usr/bin/google-chrome")
    pg = br.new_page()
    pg.set_content(doc, wait_until="networkidle", timeout=30000)
    pg.wait_for_timeout(800)
    pg.pdf(path=str(OUT), width="11in", height="8.5in", print_background=True, margin={"top":"0","bottom":"0","left":"0","right":"0"})
    br.close()
print("ok")
