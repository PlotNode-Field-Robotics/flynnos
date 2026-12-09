import { describe, expect, it } from "vitest";
import { HttpPortalClient } from "../src/api/client";
import { MockPortalClient } from "../src/api/mock";
import type { PortalClient } from "../src/api/types";
import { TOKEN_KEY, type SessionStore } from "../src/auth";
import { originFromPattern } from "../src/config";
import { parsePrUrl } from "../src/github";
import { isOwnExtensionPage } from "../src/messages";
import { isAiHost } from "../src/capture";

function store(token?: object): SessionStore {
  const data: Record<string, unknown> = token ? { [TOKEN_KEY]: token } : {};
  return {
    get: (k) => Promise.resolve(k in data ? { [k]: data[k] } : {}),
    set: (i) => Promise.resolve(void Object.assign(data, i)),
    remove: (k) => Promise.resolve(void delete data[k]),
  };
}
const live = { value: "tok", expiresAt: 10_000_000, scopes: ["capture", "digest-read"] };

describe("HttpPortalClient", () => {
  it("says not configured when the build has the placeholder", async () => {
    const c = new HttpPortalClient({ origin: null, store: store(live) });
    await expect(c.digest()).rejects.toMatchObject({ code: "not-configured" });
  });

  it("says not connected without a token (no fake data)", async () => {
    const c = new HttpPortalClient({ origin: "https://portal.example.invalid", store: store(), now: () => 0 });
    await expect(c.digest()).rejects.toMatchObject({ code: "not-connected" });
  });

  it("refuses a scope the token lacks, before any request", async () => {
    let called = false;
    const c = new HttpPortalClient({
      origin: "https://portal.example.invalid",
      store: store(live),
      now: () => 0,
      fetchFn: (() => { called = true; return Promise.resolve(new Response("{}")); }) as typeof fetch,
    });
    await expect(c.upload(new Blob(["x"]), "x.txt", { source: "file", url: null, title: null, capturedAt: "t", outside: true })).rejects.toMatchObject({ code: "scope" });
    expect(called).toBe(false);
  });

  it("sends the bearer token to the Portal origin only, without cookies", async () => {
    let seen: { url: string; init?: RequestInit } | null = null;
    const c = new HttpPortalClient({
      origin: "https://portal.example.invalid",
      store: store(live),
      now: () => 0,
      fetchFn: ((url: URL, init?: RequestInit) => {
        seen = { url: String(url), init };
        return Promise.resolve(new Response(JSON.stringify({ id: "pin-1" })));
      }) as typeof fetch,
    });
    await c.pin({ url: "https://claude.ai/x", title: "t", site: "claude.ai", pinnedAt: "t", link: null });
    expect(seen!.url).toBe("https://portal.example.invalid/api/ext/v1/pins");
    expect(seen!.init?.credentials).toBe("omit");
    expect((seen!.init?.headers as Record<string, string>).authorization).toBe("Bearer tok");
  });

  it("maps 401 to not connected", async () => {
    const c = new HttpPortalClient({
      origin: "https://portal.example.invalid",
      store: store(live),
      now: () => 0,
      fetchFn: (() => Promise.resolve(new Response("", { status: 401 }))) as typeof fetch,
    });
    await expect(c.digest()).rejects.toMatchObject({ code: "not-connected" });
  });
});

describe("MockPortalClient", () => {
  it("satisfies the interface and records calls", async () => {
    const m = new MockPortalClient();
    const c: PortalClient = m;
    await c.pin({ url: "u", title: "t", site: "s", pinnedAt: "t", link: null });
    expect(m.pins).toHaveLength(1);
    expect((await c.digest()).tiles[0]?.asOf).toBeTruthy();
  });
});

describe("config and github helpers", () => {
  it("treats the placeholder host as not configured", () => {
    expect(originFromPattern("https://portal.example.invalid/*")).toBeNull();
    expect(originFromPattern("https://portal.test.invalid/*")).toBe("https://portal.test.invalid");
    expect(originFromPattern("http://x/*")).toBeNull();
    expect(originFromPattern(undefined)).toBeNull();
  });

  it("parses only github pull request urls", () => {
    expect(parsePrUrl("https://github.com/o/r/pull/12/files")).toEqual({ repo: "o/r", pr: 12 });
    expect(parsePrUrl("https://github.com/o/r/issues/12")).toBeNull();
    expect(parsePrUrl("https://evil.example.invalid/o/r/pull/12")).toBeNull();
    expect(parsePrUrl("not a url")).toBeNull();
  });
});

describe("sender and host checks", () => {
  const id = "abcdefghijklmnop";
  it("accepts only our own extension pages for connect", () => {
    expect(isOwnExtensionPage({ id, url: `chrome-extension://${id}/popup.html` }, id)).toBe(true);
    // The options page opens in a tab, so a tab being set is fine.
    expect(isOwnExtensionPage({ id, tab: {}, url: `chrome-extension://${id}/options.html` }, id)).toBe(true);
    // A content script has our id but the web page's URL.
    expect(isOwnExtensionPage({ id, tab: {}, url: "https://example.invalid/page" }, id)).toBe(false);
    expect(isOwnExtensionPage({ id, url: "https://github.com/o/r/pull/1" }, id)).toBe(false);
    expect(isOwnExtensionPage({ id: "other", url: `chrome-extension://${id}/x` }, id)).toBe(false);
    expect(isOwnExtensionPage({ id }, id)).toBe(false);
  });
  it("types only into the four AI hosts", () => {
    expect(isAiHost("https://claude.ai/chat/x")).toBe(true);
    expect(isAiHost("https://grok.com/")).toBe(true);
    expect(isAiHost("https://claude.ai.example.invalid/")).toBe(false);
    expect(isAiHost("https://example.invalid/")).toBe(false);
  });
});
