// Lists the tests Playwright reported as flaky (failed, then passed on retry)
// from its JSON report. Usage: node scripts/flaky-report.mjs <results.json> <out.txt>
// Writes one "project: file:line title" per line (an empty file when none).
import { readFileSync, writeFileSync, existsSync } from 'node:fs';

const [input, output] = process.argv.slice(2);
if (!input || !output) {
  console.error('usage: flaky-report.mjs <results.json> <out.txt>');
  process.exit(2);
}

const flaky = new Set();
if (existsSync(input)) {
  const walk = (suite) => {
    for (const spec of suite.specs ?? []) {
      for (const t of spec.tests ?? []) {
        if (t.status === 'flaky') flaky.add(`${t.projectName}: ${spec.file}:${spec.line} ${spec.title}`);
      }
    }
    for (const child of suite.suites ?? []) walk(child);
  };
  for (const s of JSON.parse(readFileSync(input, 'utf8')).suites ?? []) walk(s);
}
const lines = [...flaky].sort();
writeFileSync(output, lines.length ? `${lines.join('\n')}\n` : '');
console.log(lines.length ? `flaky:\n${lines.join('\n')}` : 'no flaky tests');
