// The contract the Portal must offer the extension. See extension/API.md.
// Every shape here is what the Portal sends or receives; nothing is invented
// client-side (RL-16: no fake data).

export type Scope = "capture" | "codex-upload" | "digest-read";
export const ALL_SCOPES: readonly Scope[] = ["capture", "codex-upload", "digest-read"];

export interface Token {
  /** Opaque bearer token. Held only in chrome.storage.session. */
  value: string;
  /** Epoch milliseconds when it stops working. */
  expiresAt: number;
  scopes: Scope[];
}

export interface PinRequest {
  url: string;
  title: string;
  site: string;
  /** ISO 8601 UTC instant of the click. */
  pinnedAt: string;
  /** Optional ticket or decision id to link, such as FT-12 or F-058. */
  link: string | null;
}
export interface PinResponse {
  id: string;
}

export type ProposalKind = "decision" | "review";

/** A capture is always a PROPOSAL until Flynn confirms it in the Portal. */
export interface CaptureRequest {
  kind: ProposalKind;
  status: "proposal";
  /** The selected text, word for word. */
  words: string;
  /** Lowercase hex SHA-256 of `words` as UTF-8, so the Portal can verify it. */
  wordsSha256: string;
  site: string;
  /** Model name when the page shows it, otherwise null. Never guessed. */
  model: string | null;
  url: string;
  title: string;
  capturedAt: string;
}
export interface CaptureResponse {
  id: string;
}

export type UploadSource = "page" | "selection" | "pdf" | "file";

export interface UploadMeta {
  source: UploadSource;
  url: string | null;
  title: string | null;
  capturedAt: string;
  /** Always true: the Portal stores it as outside data regardless (RL-52). */
  outside: true;
}
export interface UploadResponse {
  /** Blob id, `sha256:<hex>`. */
  blob: string;
  /** Codex article the upload was attached to, when the Portal made one. */
  article: string | null;
}

export interface DigestItem {
  id: string;
  title: string;
}
export interface Tile {
  id: string;
  label: string;
  value: string;
  /** ISO 8601 instant of the reading behind `value`. */
  asOf: string;
}
export interface Digest {
  generatedAt: string;
  needsFlynn: DigestItem[];
  dueSoon: DigestItem[];
  tiles: Tile[];
}

export interface TextBlock {
  text: string;
  generatedAt: string;
}

export interface PrTicket {
  id: string;
  title: string;
  status: string;
}
export interface PrStatus {
  tickets: PrTicket[];
}

/** Why a call did not work. `not-connected` is the honest empty state. */
export type PortalErrorCode =
  | "not-configured"
  | "not-connected"
  | "scope"
  | "network"
  | "rejected"
  | "too-large";

export class PortalError extends Error {
  readonly code: PortalErrorCode;
  constructor(code: PortalErrorCode, message: string) {
    super(message);
    this.name = "PortalError";
    this.code = code;
  }
}

/** The one module-level seam: the UI talks only to this interface. */
export interface PortalClient {
  pin(req: PinRequest): Promise<PinResponse>;
  capture(req: CaptureRequest): Promise<CaptureResponse>;
  upload(file: Blob, filename: string, meta: UploadMeta): Promise<UploadResponse>;
  digest(): Promise<Digest>;
  orientCard(): Promise<TextBlock>;
  briefText(): Promise<TextBlock>;
  prStatus(repo: string, pr: number): Promise<PrStatus>;
}
