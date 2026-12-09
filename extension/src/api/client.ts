// The only module that talks to the Portal. Everything else uses PortalClient.

import { loadToken, requireScope, type SessionStore } from "../auth";
import { PortalError, type CaptureRequest, type CaptureResponse, type Digest, type PinRequest, type PinResponse, type PortalClient, type PrStatus, type Scope, type TextBlock, type Token, type UploadMeta, type UploadResponse } from "./types";

/** Portal limit is the server's call; this just stops a hopeless request early. */
export const MAX_UPLOAD_BYTES = 100 * 1024 * 1024;

export interface HttpClientDeps {
  origin: string | null;
  store: SessionStore;
  fetchFn?: typeof fetch;
  now?: () => number;
}

export class HttpPortalClient implements PortalClient {
  private readonly deps: HttpClientDeps;
  constructor(deps: HttpClientDeps) {
    this.deps = deps;
  }

  private async token(scope: Scope): Promise<{ origin: string; token: Token }> {
    const { origin } = this.deps;
    if (!origin) {
      throw new PortalError("not-configured", "This build has no Portal address yet.");
    }
    const token = await loadToken(this.deps.store, (this.deps.now ?? Date.now)());
    if (!token) throw new PortalError("not-connected", "Portal not connected.");
    requireScope(token, scope);
    return { origin, token };
  }

  private async call<T>(
    scope: Scope,
    method: "GET" | "POST",
    path: string,
    init: { json?: unknown; form?: FormData } = {},
  ): Promise<T> {
    const { origin, token } = await this.token(scope);
    const headers: Record<string, string> = { authorization: `Bearer ${token.value}` };
    let body: BodyInit | undefined;
    if (init.json !== undefined) {
      headers["content-type"] = "application/json";
      body = JSON.stringify(init.json);
    } else if (init.form) {
      body = init.form;
    }
    let res: Response;
    try {
      res = await (this.deps.fetchFn ?? fetch)(new URL(path, origin), {
        method,
        headers,
        body,
        credentials: "omit",
        redirect: "error",
      });
    } catch (e) {
      throw new PortalError("network", `Could not reach the Portal (${e instanceof Error ? e.message : String(e)}).`);
    }
    if (res.status === 401) throw new PortalError("not-connected", "Portal not connected (sign in again).");
    if (res.status === 403) throw new PortalError("scope", "The Portal says this token may not do that.");
    if (res.status === 413) throw new PortalError("too-large", "The Portal says that file is too large.");
    if (!res.ok) throw new PortalError("rejected", `The Portal refused the request (HTTP ${res.status}).`);
    return (await res.json()) as T;
  }

  pin(req: PinRequest): Promise<PinResponse> {
    return this.call("capture", "POST", "/api/ext/v1/pins", { json: req });
  }

  capture(req: CaptureRequest): Promise<CaptureResponse> {
    return this.call("capture", "POST", "/api/ext/v1/captures", { json: req });
  }

  upload(file: Blob, filename: string, meta: UploadMeta): Promise<UploadResponse> {
    if (file.size > MAX_UPLOAD_BYTES) {
      return Promise.reject(new PortalError("too-large", "That file is too large to upload."));
    }
    const form = new FormData();
    form.set("meta", JSON.stringify(meta));
    form.set("file", file, filename);
    return this.call("codex-upload", "POST", "/api/ext/v1/uploads", { form });
  }

  digest(): Promise<Digest> {
    return this.call("digest-read", "GET", "/api/ext/v1/digest");
  }

  orientCard(): Promise<TextBlock> {
    return this.call("digest-read", "GET", "/api/ext/v1/orient-card");
  }

  briefText(): Promise<TextBlock> {
    return this.call("digest-read", "GET", "/api/ext/v1/brief-text");
  }

  prStatus(repo: string, pr: number): Promise<PrStatus> {
    const q = new URLSearchParams({ repo, pr: String(pr) });
    return this.call("digest-read", "GET", `/api/ext/v1/pr-status?${q.toString()}`);
  }
}
