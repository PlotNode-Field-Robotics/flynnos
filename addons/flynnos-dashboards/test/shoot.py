"""Render every dashboard view in the harness at 1440 and 390 px, save screenshots,
and fail on any console error or page error. Usage: shoot.py OUTDIR [view ...]
Serves the repo root on a local port. Runs in CI (.github/workflows/ha-dashboards.yml)."""
import http.server, os, socketserver, sys, threading, functools
from playwright.sync_api import sync_playwright

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), '..', '..', '..'))
out = sys.argv[1]; os.makedirs(out, exist_ok=True)
views = sys.argv[2:] or ['overview', 'power', 'batteries', 'network', 'systems']
extra = [('network', 'topo', 'network-topology-synthetic'), ('network', 'red', 'network-node-offline'), ('systems', 'red', 'systems-eero-degraded'), ('overview', 'red', 'overview-eero-degraded'), ('overview', 'tf=24', 'overview-24h-clock'), ('batteries', 'down', 'batteries-pack-down'),
         ('overview', 'dis', 'overview-discharge-multiday'), ('batteries', 'dis', 'batteries-discharge-multiday'),
         ('power', 'dis&late', 'power-history-late-start'), ('systems', 'late', 'systems-history-gap')]
class Q(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *a, **k):
        pass
H = functools.partial(Q, directory=ROOT)
srv = socketserver.TCPServer(('127.0.0.1', 0), H); port = srv.server_address[1]
threading.Thread(target=srv.serve_forever, daemon=True).start()
errors = []
chrome = '/usr/bin/google-chrome' if os.path.exists('/usr/bin/google-chrome') else None
with sync_playwright() as p:
    b = p.chromium.launch(executable_path=chrome, args=['--no-sandbox'])
    jobs = [(v, '', v) for v in views] + [e for e in extra if e[0] in views]
    for view, flag, name in jobs:
        for tag, w, h in (('desk', 1440, 900), ('phone', 390, 844)):
            ctx = b.new_context(viewport={'width': w, 'height': h}, timezone_id='America/Phoenix', locale='en-US', device_scale_factor=1)
            pg = ctx.new_page()
            pg.on('console', lambda m, n=name: errors.append(f'{n}: console {m.type}: {m.text}') if m.type in ('error', 'warning') else None)
            pg.on('pageerror', lambda e, n=name: errors.append(f'{n}: pageerror: {e}'))
            pg.on('requestfailed', lambda r, n=name: errors.append(f'{n}: request failed: {r.url}'))
            q = f'?view={view}' + (f'&{flag}' if flag else '')
            pg.goto(f'http://127.0.0.1:{port}/addons/flynnos-dashboards/test/harness.html{q}')
            pg.wait_for_function('window.__ready===true', timeout=15000)
            pg.wait_for_timeout(1500)
            pg.evaluate('window.__tick()'); pg.wait_for_timeout(500)
            sw = pg.evaluate('document.documentElement.scrollWidth')
            if sw > w + 1: errors.append(f'{name}-{tag}: horizontal overflow {sw} > {w}')
            pg.screenshot(path=os.path.join(out, f'{name}-{tag}.png'), full_page=True)
            ctx.close()
    # What the cards must say when something is wrong or unknown (FT-1535, FT-1536).
    def texts(view, flag, *selectors):
        pg = b.new_page()
        pg.on('pageerror', lambda e: errors.append(f'{view}&{flag}: pageerror: {e}'))
        pg.goto(f'http://127.0.0.1:{port}/addons/flynnos-dashboards/test/harness.html?view={view}&{flag}')
        pg.wait_for_function('window.__ready===true', timeout=15000)
        pg.wait_for_timeout(500)
        got = [' | '.join(pg.locator(s).all_text_contents()) for s in selectors]
        pg.close()
        return got
    def expect(name, ok, got):
        if not ok: errors.append(f'assert {name}: got {got!r}')
    if not sys.argv[2:]:
        # a new temperature under the same state "sunny" must be drawn (FT-1545)
        pg = b.new_page()
        pg.goto(f'http://127.0.0.1:{port}/addons/flynnos-dashboards/test/harness.html?view=overview')
        pg.wait_for_function('window.__ready===true', timeout=15000)
        pg.evaluate("""() => {
          const hass = (t, at) => ({ config: { unit_system: { temperature: '°F' } }, locale: {}, callWS: async () => ({}),
            states: { 'weather.home': { entity_id: 'weather.home', state: 'sunny', last_updated: at, attributes: { temperature: t, temperature_unit: '°F' } } } });
          window.__wx = ['flynnos-weather', 'flynnos-solar-today'].map((tag) => {
            const e = document.createElement(tag); e.setConfig({}); document.body.appendChild(e); e.hass = hass(61, '2030-01-01T00:00:00Z'); return e;
          });
          window.__wx.forEach((e) => { e.hass = hass(87, '2030-01-01T01:00:00Z'); });
        }""")
        pg.wait_for_timeout(2500)  # cards paint at most every 2 s
        got = pg.evaluate("() => window.__wx.map((e) => e.shadowRoot.querySelector('.big .num, .wx .num').textContent)")
        expect('weather attributes repaint', got == ['87', '87'], got)
        pg.close()
        head, = texts('overview', 'ok', 'flynnos-header h1')
        expect('healthy house is all clear', 'Everything is running.' in head, head)
        head, notes = texts('overview', 'eg4gone', 'flynnos-header h1', 'flynnos-notices .n b')
        expect('dead EG4 reader is not all clear', 'Everything is running.' not in head, head)
        expect('dead EG4 reader is reported', 'EG4 1 not reporting' in notes and 'EG4 2 not reporting' in notes, notes)
        head, chips, notes = texts('overview', 'wangone', 'flynnos-header h1', 'flynnos-header .chips', 'flynnos-notices .n b')
        expect('unavailable WAN is unknown', 'Everything is running.' not in head and 'WAN UNKNOWN' in chips and 'WAN DOWN' not in chips and 'status unknown' in notes, (head, chips, notes))
        # the WAN sensor is the one the eero reader publishes; without it nothing is all clear (FT-1703)
        head, chips = texts('overview', 'ok', 'flynnos-header h1', 'flynnos-header .chips')
        expect('healthy WAN reads online', 'ONLINE' in chips, (head, chips))
        head, chips, notes = texts('overview', 'wanmissing', 'flynnos-header h1', 'flynnos-header .chips', 'flynnos-notices .n b')
        expect('missing WAN sensor is not all clear', 'Everything is running.' not in head and 'WAN UNKNOWN' in chips and 'status unknown' in notes, (head, chips, notes))
        rows, = texts('systems', 'wanmissing', 'flynnos-vitals .svc div')
        expect('vitals lists a missing WAN as unknown', 'eero WANunknown' in rows, rows)
        for flag in ('wangone', 'wanmissing'):
            drawn, = texts('network', flag, 'flynnos-network-map svg text')
            expect(f'map draws {flag} as unknown', 'WAN UNKNOWN' in drawn and 'WAN DOWN' not in drawn, drawn)
        # the WAN tile speaks only about the WAN; the mesh warning stays in the header and notices (FT-1941)
        for view, flag, want in (('network', 'red', 'Online'), ('network', 'wangone', 'Unknown'), ('network', 'wanmissing', 'Unknown')):
            tiles, = texts(view, flag, 'flynnos-stat .st:has(.lbl:text-is("WAN"))')
            expect(f'WAN tile {flag}', want in tiles and 'Degraded' not in tiles and 'eero node' not in tiles, tiles)
        chips, notes = texts('overview', 'red', 'flynnos-header .chips', 'flynnos-notices .n b')
        expect('mesh warning stays', 'DEGRADED' in chips and 'eero Node C is offline' in notes, (chips, notes))
        # 'Last seen' is when the device was last heard from, not when its Up entity last moved (FT-1941)
        pg = b.new_page()
        pg.on('pageerror', lambda e: errors.append(f'last seen: pageerror: {e}'))
        pg.goto(f'http://127.0.0.1:{port}/addons/flynnos-dashboards/test/harness.html?view=overview')
        pg.wait_for_function('window.__ready===true', timeout=15000)
        pg.evaluate("""() => {
          const now = Date.now(); const at = (ms) => new Date(now - ms).toISOString(); const D = 4 * 86400e3; const H = 2 * 3600e3;
          const st = (state, age) => ({ state, attributes: {}, last_changed: at(age), last_updated: at(age) });
          const up = 'binary_sensor.eg4_1_up';
          const mk = (states, { entities, connected, history = [] } = {}) => ({ states, entities, connected, config: {}, locale: {},
            callWS: async (m) => Object.fromEntries(m.entity_ids.map((id) => [id, history.map(([s, age]) => ({ s, lu: (now - age) / 1000 }))])) });
          const card = (cfg, hass) => { const e = document.createElement('flynnos-status-tile'); e.setConfig({ name: 'T', entity: up, ...cfg }); document.body.appendChild(e); e.hass = hass; return e; };
          const reg = { [up]: { device_id: 'd1' }, 'sensor.other_name_power': { device_id: 'd1' } };
          /* history is cached by entity list, so each down case has its own id */
          const down = (id, cur, history) => card({ entity: id }, mk({ [id]: cur }, { history }));
          const dead = st('unavailable', 60e3);
          window.__ls = {
            registry: card({}, mk({ [up]: st('on', D), 'sensor.other_name_power': st('5', 4e3) }, { entities: reg })),
            prefix: card({}, mk({ [up]: st('on', D), 'sensor.eg4_1_pv_power': st('5', 300e3) })),
            quiet: card({}, mk({ [up]: st('on', D), 'sensor.eg4_1_pv_power': st('5', H) })),
            unavailableSibling: card({}, mk({ [up]: st('on', D), 'sensor.eg4_1_pv_power': st('unavailable', 4e3) })),
            downKnown: down('binary_sensor.one_up', dead, [['on', D], ['unavailable', H]]),
            offKnown: down('binary_sensor.two_up', st('off', H), [['on', D], ['off', H]]),
            downUnknown: down('binary_sensor.three_up', dead, [['unavailable', D]]),
            ha: card({ icon: 'ha', entity: 'sensor.sun_next_dawn' }, mk({ 'sensor.sun_next_dawn': st('x', D) }, { connected: true })),
            haOffline: card({ icon: 'ha', entity: 'sensor.sun_next_dawn' }, mk({ 'sensor.sun_next_dawn': st('x', D) }, { connected: false })),
            later: card({}, mk({ [up]: st('on', D), 'sensor.eg4_1_pv_power': st('5', H) })),
            laterReg: card({}, mk({ [up]: st('on', D), 'sensor.other_name_power': st('5', H) }, { entities: reg })),
          };
          window.__first = ['later', 'laterReg'].map((k) => window.__ls[k].shadowRoot.querySelector('.seen').textContent);
          /* a sibling reporting must repaint the tile although the Up entity did not change */
          for (const [k, id, entities] of [['later', 'sensor.eg4_1_pv_power'], ['laterReg', 'sensor.other_name_power', reg]]) {
            const e = window.__ls[k]; e.hass = mk({ [up]: e.hass.states[up], [id]: st('7', 1e3) }, { entities });
          }
        }""")
        got = pg.evaluate('window.__first')
        expect('last seen before the sibling reports', got == ['—', '—'], got)
        pg.wait_for_timeout(2500)  # cards paint at most every 2 s
        got = pg.evaluate("() => Object.fromEntries(Object.entries(window.__ls).map(([k, e]) => [k, e.shadowRoot.querySelector('.seen').textContent]))")
        want = {'registry': 'now', 'prefix': '5 m', 'quiet': '—', 'unavailableSibling': '—', 'downKnown': '2 h', 'offKnown': '2 h', 'downUnknown': '—', 'ha': 'now', 'haOffline': '—', 'later': 'now', 'laterReg': 'now'}
        expect('last seen', got == want, got)
        pg.close()
        head, notes = texts('overview', 'fo=stale', 'flynnos-header h1', 'flynnos-notices .n b')
        expect('stale backup raises a notice', 'Everything is running.' not in head and 'sea backup stale' in notes, (head, notes))
        expect('healthy problem flags raise none', 'flynnosd problem' not in notes and 'Something is down' not in notes, notes)
        rows, = texts('systems', 'fo=stale', 'flynnos-vitals .svc div')
        expect('vitals lists export problem flags', 'flynnosdok' in rows and 'sea backup staleproblem' in rows, rows)
        head, notes = texts('overview', 'fo=dead', 'flynnos-header h1', 'flynnos-notices .n b')
        expect('dead export is not all clear', 'Everything is running.' not in head and 'FlynnOS status not reporting' in notes, (head, notes))
        head, notes = texts('overview', 'fo=unk', 'flynnos-header h1', 'flynnos-notices .n b')
        expect('unknown problem flag is not all clear', 'Everything is running.' not in head and 'FlynnOS status partly unknown' in notes, (head, notes))
    b.close()
if errors:
    print('\n'.join(sorted(set(errors)))); sys.exit(1)
print('ok: no console errors')
