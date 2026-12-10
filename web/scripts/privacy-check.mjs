// The privacy gate over dist/ (R1: nothing private ships in the public
// build). It fails on:
//   - a private key block or a token-shaped string,
//   - an e-mail address,
//   - an IPv4 address other than loopback and the unspecified address,
//   - a host name ending in .local, .lan or .internal,
//   - a URL whose host is not on the short allow list (names inside library
//     code that are never fetched). Nothing may load from another host.
// It prints file names and the kind of match, never the matched text.
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { extname, join, relative } from 'node:path';

const dist = process.argv[2] ?? new URL('../dist/', import.meta.url).pathname;
const TEXT = new Set(['.html', '.js', '.css', '.svg', '.json', '.webmanifest', '.txt']);
// github.com: the GitHub screen's plain links out (anchors, built from a
// repository name and a number); nothing is loaded from it (the CSP is unchanged).
const ALLOWED_HOSTS = new Set(['www.w3.org', 'svelte.dev', 'bit.ly', 'github.com']);

const CHECKS = [
  ['private key block', /-----BEGIN [A-Z ]*PRIVATE KEY-----/],
  ['github token', /\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{30,}\b|github_pat_[A-Za-z0-9_]{30,}/],
  ['cloud key', /\bAKIA[0-9A-Z]{16}\b/],
  ['bearer-looking token', /\bBearer [A-Za-z0-9._~+/-]{24,}/],
  ['e-mail address', /\b[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+\.[A-Za-z]{2,}\b/],
  ['local host name', /\b[a-z0-9-]+\.(?:local|lan|internal)\b/i],
];

function* walk(dir) {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) yield* walk(p);
    else yield p;
  }
}

function ipv4Problem(text) {
  for (const m of text.matchAll(/(?<![\d.])(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})(?![\d.])/g)) {
    const o = m.slice(1).map(Number);
    if (o.some((n) => n > 255)) continue; // a version string, not an address
    if (o[0] === 127 || o.every((n) => n === 0)) continue;
    return true;
  }
  return false;
}

let bad = 0;
let files = 0;
for (const file of walk(dist)) {
  if (!TEXT.has(extname(file))) continue;
  files += 1;
  const text = readFileSync(file, 'utf8');
  const rel = relative(dist, file);
  const found = [];
  for (const [what, re] of CHECKS) if (re.test(text)) found.push(what);
  if (ipv4Problem(text)) found.push('IPv4 address');
  for (const m of text.matchAll(/\bhttps?:\/\/([A-Za-z0-9.-]+)/g)) {
    if (!ALLOWED_HOSTS.has(m[1].toLowerCase())) {
      found.push('URL to a host not on the allow list');
      break;
    }
  }
  for (const what of found) {
    console.error(`privacy: ${rel}: ${what}`);
    bad += 1;
  }
}
if (files === 0) {
  console.error(`privacy: no files found under ${dist}`);
  process.exit(1);
}
if (bad) process.exit(1);
console.log(`privacy: ${files} files clean`);
