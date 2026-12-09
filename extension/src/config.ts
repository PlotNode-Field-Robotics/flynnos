// The Portal origin is a build-time value (see README: portal.config.json).
// The manifest holds exactly one host permission, and this is it.

export const PLACEHOLDER_HOST = "portal.example.invalid";

export interface PortalConfig {
  /** `https://host` with no path, or null while the build still has the placeholder. */
  origin: string | null;
}

/** Turn a manifest host pattern such as `https://host/*` into an origin. */
export function originFromPattern(pattern: string | undefined): string | null {
  if (!pattern) return null;
  const m = /^(https:\/\/[^/*]+)\/\*$/.exec(pattern);
  if (!m || !m[1]) return null;
  const origin = m[1];
  if (new URL(origin).hostname === PLACEHOLDER_HOST) return null;
  return origin;
}

export function portalConfig(): PortalConfig {
  const hosts = chrome.runtime.getManifest().host_permissions ?? [];
  return { origin: originFromPattern(hosts[0]) };
}
