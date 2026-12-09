// A test double for PortalClient. It is imported only by tests and is never
// reachable from an entry point, so it is not in the built extension.
// It records what it was given and returns canned, clearly synthetic replies.

import type {
  CaptureRequest,
  CaptureResponse,
  Digest,
  PinRequest,
  PinResponse,
  PortalClient,
  PrStatus,
  TextBlock,
  UploadMeta,
  UploadResponse,
} from "./types";

export class MockPortalClient implements PortalClient {
  pins: PinRequest[] = [];
  captures: CaptureRequest[] = [];
  uploads: { filename: string; size: number; meta: UploadMeta }[] = [];
  digestReply: Digest = {
    generatedAt: "2000-01-01T00:00:00.000Z",
    needsFlynn: [{ id: "FT-1", title: "Synthetic item" }],
    dueSoon: [],
    tiles: [{ id: "t1", label: "Synthetic tile", value: "1", asOf: "2000-01-01T00:00:00.000Z" }],
  };
  orientReply: TextBlock = { text: "SYNTHETIC ORIENT CARD", generatedAt: "2000-01-01T00:00:00.000Z" };
  briefReply: TextBlock = { text: "SYNTHETIC BRIEF", generatedAt: "2000-01-01T00:00:00.000Z" };
  prReply: PrStatus = { tickets: [{ id: "FT-1", title: "Synthetic", status: "doing" }] };

  pin(req: PinRequest): Promise<PinResponse> {
    this.pins.push(req);
    return Promise.resolve({ id: `pin-${this.pins.length}` });
  }
  capture(req: CaptureRequest): Promise<CaptureResponse> {
    this.captures.push(req);
    return Promise.resolve({ id: `cap-${this.captures.length}` });
  }
  upload(file: Blob, filename: string, meta: UploadMeta): Promise<UploadResponse> {
    this.uploads.push({ filename, size: file.size, meta });
    return Promise.resolve({ blob: `sha256:${"0".repeat(64)}`, article: null });
  }
  digest(): Promise<Digest> {
    return Promise.resolve(this.digestReply);
  }
  orientCard(): Promise<TextBlock> {
    return Promise.resolve(this.orientReply);
  }
  briefText(): Promise<TextBlock> {
    return Promise.resolve(this.briefReply);
  }
  prStatus(): Promise<PrStatus> {
    return Promise.resolve(this.prReply);
  }
}
