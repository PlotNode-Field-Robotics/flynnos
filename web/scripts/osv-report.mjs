// OSV report for the web lockfile (report only, M7 / P12). Posts every
// package name and version in package-lock.json to the public OSV API and
// prints a markdown table of the ones with advisories. It sends package
// names and versions only, which are public. It never fails the run; a
// network error is reported as such.
import { readFileSync } from 'node:fs';

const lock = JSON.parse(readFileSync(new URL('../package-lock.json', import.meta.url), 'utf8'));
const pkgs = [];
for (const [path, info] of Object.entries(lock.packages ?? {})) {
  if (!path.startsWith('node_modules/') || !info.version) continue;
  pkgs.push({ name: path.split('node_modules/').pop(), version: info.version, dev: !!info.dev });
}

try {
  const hits = [];
  for (let i = 0; i < pkgs.length; i += 500) {
    const chunk = pkgs.slice(i, i + 500);
    const res = await fetch('https://api.osv.dev/v1/querybatch', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        queries: chunk.map((p) => ({
          package: { name: p.name, ecosystem: 'npm' },
          version: p.version,
        })),
      }),
    });
    if (!res.ok) throw new Error(`OSV answered ${res.status}`);
    const body = await res.json();
    body.results.forEach((r, j) => {
      const vulns = (r.vulns ?? []).map((v) => v.id);
      if (vulns.length) hits.push({ ...chunk[j], vulns });
    });
  }
  console.log(`OSV checked ${pkgs.length} packages: ${hits.length} with advisories.\n`);
  if (hits.length) {
    console.log('| package | version | dev only | advisories |');
    console.log('|---|---|---|---|');
    for (const h of hits) console.log(`| ${h.name} | ${h.version} | ${h.dev} | ${h.vulns.join(', ')} |`);
  }
} catch (e) {
  console.log(`OSV report unavailable: ${e instanceof Error ? e.message : e}`);
}
