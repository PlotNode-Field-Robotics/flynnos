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
    b.close()
if errors:
    print('\n'.join(sorted(set(errors)))); sys.exit(1)
print('ok: no console errors')
