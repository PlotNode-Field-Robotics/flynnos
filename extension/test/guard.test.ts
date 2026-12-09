import { describe, expect, it } from "vitest";
import { checkManifest, scanText, validateOrigin } from "../scripts/lib.mjs";

const allow = {
  permissions: ["activeTab", "storage"],
  host_permissions: ["https://portal.example.invalid/*"],
  optional_permissions: [],
  optional_host_permissions: ["https://github.com/*"],
};
const good = {
  manifest_version: 3,
  permissions: ["storage", "activeTab"],
  host_permissions: ["https://portal.example.invalid/*"],
  optional_host_permissions: ["https://github.com/*"],
  content_security_policy: { extension_pages: "script-src 'self'; connect-src https://portal.example.invalid; object-src 'none'" },
};

describe("manifest guard", () => {
  it("accepts a manifest equal to the allowlist (order ignored)", () => {
    expect(checkManifest(good, allow)).toEqual([]);
  });
  it("fails when a host is added", () => {
    const m = { ...good, host_permissions: [...good.host_permissions, "https://*/*"] };
    expect(checkManifest(m, allow).join()).toContain("host_permissions differs");
  });
  it("fails when a permission or optional permission is added", () => {
    expect(checkManifest({ ...good, permissions: [...good.permissions, "tabs"] }, allow)).not.toEqual([]);
    expect(checkManifest({ ...good, optional_permissions: ["history"] }, allow)).not.toEqual([]);
    expect(checkManifest({ ...good, optional_host_permissions: [] }, allow)).not.toEqual([]);
  });
  it("fails on content_scripts and a loose CSP", () => {
    expect(checkManifest({ ...good, content_scripts: [{ matches: ["<all_urls>"] }] }, allow)).not.toEqual([]);
    const loose = { ...good, content_security_policy: { extension_pages: "script-src 'self' 'unsafe-eval'; connect-src https://portal.example.invalid" } };
    expect(checkManifest(loose, allow).join()).toContain("unsafe-eval");
  });
  it("fails on sandbox, oauth2, key and update_url", () => {
    for (const k of ["sandbox", "oauth2", "key", "update_url"]) {
      expect(checkManifest({ ...good, [k]: "x" }, allow).join(), k).toContain(k);
    }
  });
  it("requires connect-src to be exactly the Portal origin", () => {
    const csp = (c: string) => ({ ...good, content_security_policy: { extension_pages: `script-src 'self'; ${c}` } });
    expect(checkManifest(csp("connect-src https://portal.example.invalid https://other.example.invalid"), allow)).not.toEqual([]);
    expect(checkManifest(csp("object-src 'none'"), allow)).not.toEqual([]);
    expect(checkManifest(csp("connect-src https://other.example.invalid"), allow)).not.toEqual([]);
  });
  it("maps the PORTAL token to the build's origin", () => {
    const real = "https://portal.test.invalid";
    const m = {
      ...good,
      host_permissions: [`${real}/*`],
      content_security_policy: { extension_pages: `script-src 'self'; connect-src ${real}` },
    };
    expect(checkManifest(m, { ...allow, host_permissions: ["PORTAL"] }, real)).toEqual([]);
    expect(checkManifest(m, { ...allow, host_permissions: ["PORTAL"] })).not.toEqual([]);
  });
});

describe("portal origin", () => {
  it("accepts https origins only, with no path or wildcard", () => {
    expect(validateOrigin("https://portal.test.invalid")).toBe("https://portal.test.invalid");
    expect(() => validateOrigin("http://x.invalid")).toThrow();
    expect(() => validateOrigin("https://x.invalid/")).toThrow();
    expect(() => validateOrigin("https://x.invalid/path")).toThrow();
    expect(() => validateOrigin("https://*.invalid")).toThrow();
  });
});

describe("privacy scan", () => {
  it("passes clean text and allowed hosts", () => {
    expect(scanText("a.js", "fetch('https://claude.ai/new'); const v = '1.2.3';")).toEqual([]);
  });
  it("flags addresses, emails, tokens, keys and unknown hosts without echoing them", () => {
    const bad = [
      "10.1.2.3",
      "someone@example.invalid",
      "ghp_" + "a".repeat(30),
      "-----BEGIN PRIVATE KEY-----",
      "https://elsewhere.example.invalid/x",
      "Bearer " + "x".repeat(30),
    ];
    for (const b of bad) {
      const out = scanText("a.js", b);
      expect(out.length, b).toBeGreaterThan(0);
      expect(out.join()).not.toContain(b);
    }
  });
});
