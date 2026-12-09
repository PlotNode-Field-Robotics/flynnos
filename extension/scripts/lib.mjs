// Shared, pure helpers for the build, the manifest guard and the privacy check.

export const PLACEHOLDER_ORIGIN = "https://portal.example.invalid";

/** @param {string} origin */
export function validateOrigin(origin) {
  let u;
  try {
    u = new URL(origin);
  } catch {
    throw new Error(`Portal origin is not a URL: ${origin}`);
  }
  if (u.protocol !== "https:") throw new Error("Portal origin must be https.");
  if (u.origin !== origin) throw new Error("Portal origin must be just https://host (no path, no trailing slash).");
  if (origin.includes("*")) throw new Error("Portal origin must not contain a wildcard.");
  return origin;
}

/**
 * Compare a manifest's permission surface with the checked-in allowlist.
 * Returns a list of human-readable problems (empty = fine).
 * @param {Record<string, unknown>} manifest
 * @param {Record<string, unknown>} allow
 */
export function checkManifest(manifest, allow, portalOrigin = PLACEHOLDER_ORIGIN) {
  const problems = [];
  // The one host permission is the Portal origin: the allowlist names it "PORTAL".
  allow = { ...allow, host_permissions: (allow.host_permissions ?? []).map((h) => (h === "PORTAL" ? `${portalOrigin}/*` : h)) };
  const sorted = (v) => JSON.stringify([...(Array.isArray(v) ? v : [])].sort());
  for (const key of ["permissions", "host_permissions", "optional_permissions", "optional_host_permissions"]) {
    const have = manifest[key] ?? [];
    const want = allow[key] ?? [];
    if (sorted(have) !== sorted(want)) {
      problems.push(`${key} differs: manifest ${JSON.stringify(have)} vs allowlist ${JSON.stringify(want)}`);
    }
  }
  // Keys that would open more access without being a "permission".
  for (const key of ["content_scripts", "externally_connectable", "web_accessible_resources", "declarative_net_request", "devtools_page", "chrome_url_overrides", "commands", "sandbox", "oauth2", "key", "update_url"]) {
    if (key in manifest) problems.push(`manifest has "${key}", which is not allowed (add it to the design first)`);
  }
  const csp = manifest.content_security_policy;
  const pages = csp && typeof csp === "object" ? csp.extension_pages : undefined;
  if (typeof pages !== "string") {
    problems.push("content_security_policy.extension_pages is missing");
  } else {
    for (const bad of ["unsafe-eval", "unsafe-inline", "wasm-unsafe-eval", "http:", "*"]) {
      if (pages.includes(bad)) problems.push(`CSP contains ${bad}`);
    }
    if (!/script-src 'self'(;|$)/.test(pages)) problems.push("CSP script-src must be exactly 'self'");
    const connect = /(?:^|;)\s*connect-src ([^;]*)/.exec(pages);
    if (!connect || connect[1]?.trim() !== portalOrigin) {
      problems.push("CSP connect-src must be exactly the Portal origin");
    }
  }
  if (manifest.manifest_version !== 3) problems.push("manifest_version must be 3");
  return problems;
}

// ---- privacy scan over built output ----

/** Hosts the built extension may name. Anything else is a finding. */
export const ALLOWED_HOSTS = [
  "portal.example.invalid",
  "claude.ai",
  "chatgpt.com",
  "gemini.google.com",
  "grok.com",
  "github.com",
  "www.w3.org",
];

const PATTERNS = [
  ["ipv4 address", /\b(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)\b/],
  ["email address", /\b[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+\.[A-Za-z]{2,}\b/],
  ["github token", /\b(?:ghp|gho|ghs|ghu|github_pat)_[A-Za-z0-9_]{20,}/],
  ["private key block", /-----BEGIN [A-Z ]*PRIVATE KEY-----/],
  ["bearer literal", /Bearer\s+[A-Za-z0-9._~+/-]{20,}/],
  ["long hex secret", /\b[0-9a-f]{40,}\b/i],
];

/**
 * @param {string} name file name for messages
 * @param {string} text file contents
 * @returns {string[]} problems (never include the matched text)
 */
export function scanText(name, text) {
  const problems = [];
  for (const [label, re] of PATTERNS) {
    if (re.test(text)) problems.push(`${name}: looks like a ${label}`);
  }
  for (const m of text.matchAll(/https?:\/\/([A-Za-z0-9.-]+)/g)) {
    const host = m[1] ?? "";
    if (!ALLOWED_HOSTS.some((h) => host === h || host.endsWith(`.${h}`))) {
      problems.push(`${name}: names a host that is not on the allowlist`);
    }
  }
  return [...new Set(problems)];
}
