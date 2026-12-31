"""Load the FlynnOS cards and dashboard into the real Home Assistant of the
testbench, open every view at 1440 and 390 px in headless Chrome, and fail on any
console error, page error, hui-error-card or view that renders no flynnos card.
Screenshots go to OUTDIR. Python because Playwright is Python/JS (Rust has no
supported client); this is the only non-Rust piece of the testbench.

usage: dashboards.py HA_URL AUTH_JSON DASHBOARD_JSON OUTDIR ROWS_FILE
Rows are appended to ROWS_FILE in the same format `tb` writes."""
import json, os, re, sys
from playwright.sync_api import sync_playwright

base, auth_file, dash_file, out, rows = sys.argv[1:6]
auth = json.load(open(auth_file))
# The dashboard holds placeholders for private names; the testbench fills them with
# the made-up ones in values.example.json, as a deploy fills the real ones.
folder = os.path.dirname(os.path.abspath(dash_file))
sys.path.insert(0, folder)
from fill import fill  # noqa: E402
dash = json.loads(fill(open(dash_file).read(), json.load(open(os.path.join(folder, "values.example.json")))))
# The house's own cards (custom:@HOUSE@-...) come from outside this repository,
# so the testbench cannot render them and leaves out the ones named in
# outside-cards.json. Any other unknown card still fails.
house = json.load(open(os.path.join(folder, "values.example.json")))["HOUSE"]
outside = {f"custom:{house}-{n}" for n in json.load(open(os.path.join(folder, "outside-cards.json")))}
for view in dash["views"]:
    for section in view.get("sections", []):
        section["cards"] = [c for c in section.get("cards", []) if c.get("type") not in outside]
os.makedirs(out, exist_ok=True)
results = []
# The url_path of the live dashboard on the owner's Home Assistant; the cards link into it.
DASH = "flynnos-home"


def check(name, ok, detail=""):
    results.append((ok, name, detail))
    print(("PASS " if ok else "FAIL ") + f"[dashboards] {name}: {detail}")


tokens = {
    "access_token": auth["access_token"], "token_type": "Bearer", "expires_in": 1800,
    "hassUrl": base, "clientId": auth["client_id"], "expires": 4102444800000,
    "refresh_token": auth["refresh_token"],
}
init = "localStorage.setItem('hassTokens', %s);" % json.dumps(json.dumps(tokens))
chrome = '/usr/bin/google-chrome' if os.path.exists('/usr/bin/google-chrome') else None
errors = []

with sync_playwright() as p:
    b = p.chromium.launch(executable_path=chrome, args=['--no-sandbox'])
    ctx = b.new_context(viewport={'width': 1440, 'height': 900}, locale='en-US', timezone_id='UTC')
    ctx.add_init_script(init)
    pg = ctx.new_page()
    tag = ['setup']
    pg.on('console', lambda m: errors.append(f"{tag[0]}: console {m.type}: {m.text}") if m.type == 'error' else None)
    pg.on('pageerror', lambda e: errors.append(f"{tag[0]}: pageerror: {e}"))
    pg.goto(base + '/')
    pg.wait_for_selector('home-assistant', state='attached', timeout=60000)
    pg.wait_for_function("document.querySelector('home-assistant') && document.querySelector('home-assistant').hass && document.querySelector('home-assistant').hass.connection", timeout=60000)
    check("the frontend loads and connects with the testbench owner token", True, "websocket up")

    def ws(msg):
        r = pg.evaluate("(m) => document.querySelector('home-assistant').hass.callWS(m).then(r => ({ok: true, r}), e => ({ok: false, e: JSON.stringify(e)}))", msg)
        if not r['ok']:
            raise RuntimeError(f"websocket call {msg['type']} was refused: {r['e']}")
        return r['r']

    res = ws({"type": "lovelace/resources"})
    if not any('flynnos-cards.js' in r['url'] for r in res):
        ws({"type": "lovelace/resources/create", "res_type": "module", "url": "/local/flynnos/flynnos-cards.js?v=testbench"})
    res = ws({"type": "lovelace/resources"})
    mods = [r['url'] for r in res if 'flynnos-cards.js' in r['url'] and r.get('type') == 'module']
    check("flynnos-cards.js registered as a Lovelace module resource", len(mods) == 1, ", ".join(mods) or "none")
    ws({"type": "lovelace/dashboards/create", "url_path": DASH, "title": "FlynnOS", "icon": "mdi:hexagon-multiple-outline",
        "show_in_sidebar": True, "require_admin": False, "mode": "storage"})
    ws({"type": "lovelace/config/save", "url_path": DASH, "config": dash})
    saved = ws({"type": "lovelace/config", "url_path": DASH})
    check(f"dashboards/flynnos.json saved and read back as dashboard /{DASH}", saved == dash,
          f"{len(saved.get('views', []))} of {len(dash['views'])} views read back")

    for view in dash['views']:
        for label, w, h in (('desk', 1440, 900), ('phone', 390, 844)):
            name = f"{view['path']}-{label}"
            tag[0] = name
            pg.set_viewport_size({'width': w, 'height': h})
            pg.goto(f"{base}/{DASH}/{view['path']}")
            pg.wait_for_selector('hui-view, hui-sections-view, hui-masonry-view', state='attached', timeout=60000)
            pg.wait_for_timeout(4000)
            cards = pg.evaluate("""() => {
              const seen = new Set();
              const walk = (root) => { for (const el of root.querySelectorAll('*')) {
                if (el.localName.startsWith('flynnos-')) seen.add(el.localName);
                if (el.shadowRoot) walk(el.shadowRoot); } };
              walk(document); return [...seen]; }""")
            err_cards = pg.evaluate("""() => { let n = 0; const walk = (root) => { for (const el of root.querySelectorAll('*')) {
                if (el.localName === 'hui-error-card') n++;
                if (el.shadowRoot) walk(el.shadowRoot); } };
              walk(document); return n; }""")
            pg.screenshot(path=os.path.join(out, f"{name}.png"), full_page=True)
            want = set(re.findall(r'custom:(flynnos-[a-z0-9-]+)', json.dumps(view)))
            missing = sorted(want - set(cards))
            if want:
                check(f"{name}: every flynnos card in the view rendered", not missing,
                      f"missing {', '.join(missing)}" if missing else ", ".join(sorted(cards)))
            else:
                # A view built only from HA's standard cards (e.g. History) has no flynnos cards:
                # require that it rendered cards at all instead of passing on an empty set.
                hui = pg.evaluate("""() => { let n = 0; const walk = (root) => { for (const el of root.querySelectorAll('*')) {
                    if (/^hui-.*-card$/.test(el.localName) && el.localName !== 'hui-error-card') n++;
                    if (el.shadowRoot) walk(el.shadowRoot); } };
                  walk(document); return n; }""")
                check(f"{name}: standard HA cards rendered (no flynnos cards in this view)", hui > 0, f"{hui} cards")
            check(f"{name}: no hui-error-card", err_cards == 0, f"{err_cards} error cards")
    # The energy card links into the power view of the live dashboard (url_path DASH).
    link = pg.evaluate("() => { const c = customElements.get('flynnos-energy'); return c && c.defaults ? c.defaults.link : null; }")
    check(f"the energy card's default link opens /{DASH}/power", link == f"/{DASH}/power", str(link))
    b.close()

check("no console errors or page errors in any view", not errors, "; ".join(sorted(set(errors)))[:1500] or "none")
with open(rows, 'a') as f:
    for ok, name, detail in results:
        f.write(f"{'PASS' if ok else 'FAIL'}\tdashboards\t{name}\t{detail}\n")
sys.exit(0 if all(r[0] for r in results) else 1)
