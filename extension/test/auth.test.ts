import { describe, expect, it } from "vitest";
import { TOKEN_KEY, buildAuthorizeUrl, connect, loadToken, parseRedirect, pkceChallenge, saveToken, type SessionStore } from "../src/auth";

function fakeStore(): SessionStore & { data: Record<string, unknown> } {
  const data: Record<string, unknown> = {};
  return {
    data,
    get: (k) => Promise.resolve(k in data ? { [k]: data[k] } : {}),
    set: (items) => {
      Object.assign(data, items);
      return Promise.resolve();
    },
    remove: (k) => {
      delete data[k];
      return Promise.resolve();
    },
  };
}

const redirectUri = "https://abcdef.chromiumapp.org/";

describe("token store", () => {
  it("returns a live token and drops an expired one", async () => {
    const s = fakeStore();
    await saveToken(s, { value: "t", expiresAt: 100_000, scopes: ["capture"] });
    expect((await loadToken(s, 1000))?.value).toBe("t");
    expect(await loadToken(s, 100_000)).toBeNull();
    expect(s.data[TOKEN_KEY]).toBeUndefined();
  });
});

describe("pkce and redirect", () => {
  it("matches the RFC 7636 example", async () => {
    expect(await pkceChallenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")).toBe(
      "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
    );
  });

  it("builds the authorize url with S256 and the scopes", () => {
    const u = new URL(
      buildAuthorizeUrl({ origin: "https://portal.example.invalid", clientId: "id", redirectUri, scopes: ["capture", "digest-read"], state: "s", challenge: "c" }),
    );
    expect(u.pathname).toBe("/ext/authorize");
    expect(u.searchParams.get("scope")).toBe("capture digest-read");
    expect(u.searchParams.get("code_challenge_method")).toBe("S256");
  });

  it("checks state and destination on the redirect", () => {
    expect(parseRedirect(`${redirectUri}?code=abc&state=s`, redirectUri, "s")).toBe("abc");
    expect(() => parseRedirect(`${redirectUri}?code=abc&state=x`, redirectUri, "s")).toThrow();
    expect(() => parseRedirect("https://evil.example.invalid/?code=abc&state=s", redirectUri, "s")).toThrow();
    expect(() => parseRedirect(`${redirectUri}?error=denied&state=s`, redirectUri, "s")).toThrow();
  });
});

describe("connect", () => {
  it("trades the code for a scoped token and stores it", async () => {
    const s = fakeStore();
    let sentBody: Record<string, string> = {};
    const token = await connect("https://portal.example.invalid", {
      store: s,
      clientId: "id",
      redirectUri,
      now: () => 1_000,
      launch: (url) => {
        const state = new URL(url).searchParams.get("state");
        return Promise.resolve(`${redirectUri}?code=the-code&state=${state}`);
      },
      fetchFn: ((_url: unknown, init?: RequestInit) => {
        sentBody = JSON.parse(String(init?.body)) as Record<string, string>;
        return Promise.resolve(new Response(JSON.stringify({ access_token: "tok", expires_in: 600, scope: "capture digest-read bogus" })));
      }) as typeof fetch,
    });
    expect(sentBody.code).toBe("the-code");
    expect(sentBody.code_verifier).toBeTruthy();
    expect(token).toEqual({ value: "tok", expiresAt: 601_000, scopes: ["capture", "digest-read"] });
    expect((await loadToken(s, 2000))?.value).toBe("tok");
  });

  it("reports a closed sign-in window as not connected", async () => {
    await expect(
      connect("https://portal.example.invalid", {
        store: fakeStore(),
        clientId: "id",
        redirectUri,
        launch: () => Promise.reject(new Error("closed")),
        fetchFn: fetch,
      }),
    ).rejects.toMatchObject({ code: "not-connected" });
  });

  it("refuses a nonsense expires_in and does not follow redirects", async () => {
    for (const bad of [0, -5, 1e12, Number.NaN]) {
      let init: RequestInit | undefined;
      await expect(
        connect("https://portal.example.invalid", {
          store: fakeStore(),
          clientId: "id",
          redirectUri,
          launch: (url) => Promise.resolve(`${redirectUri}?code=c&state=${new URL(url).searchParams.get("state")}`),
          fetchFn: ((_u: unknown, i?: RequestInit) => {
            init = i;
            return Promise.resolve(new Response(JSON.stringify({ access_token: "tok", expires_in: bad, scope: "capture" })));
          }) as typeof fetch,
        }),
      ).rejects.toMatchObject({ code: "rejected" });
      expect(init?.redirect).toBe("error");
    }
  });
});
