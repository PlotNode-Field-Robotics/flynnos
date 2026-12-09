// Pure builders for what we send to the Portal. No chrome.* here, so they test
// without a browser.

import type { CaptureRequest, PinRequest, ProposalKind, UploadMeta, UploadSource } from "./api/types";

/** What the injected page function reports back. All of it is outside data. */
export interface PageSnapshot {
  url: string;
  title: string;
  selection: string;
  /** Model name read from the page when visible, else null. */
  model: string | null;
  /** Page text (document body innerText), only filled when asked for. */
  text: string | null;
}

export const LINK_RE = /^(FT|F|CP|OL|RL|IN|PE|SV|DV|AS|PL|PJ|ST|SP|CDX)-\d+(\.\d+)?$/;

export function normalizeLink(input: string): string | null {
  const s = input.trim().toUpperCase();
  if (s === "") return null;
  if (!LINK_RE.test(s)) throw new Error("A link looks like FT-12 or F-058.");
  return s;
}

export function siteOf(url: string): string {
  try {
    return new URL(url).hostname;
  } catch {
    return "";
  }
}

/** Only http(s) pages can be pinned or captured; chrome:// and file:// cannot. */
export function isCapturableUrl(url: string | undefined): url is string {
  return !!url && /^https?:\/\//.test(url);
}

export function buildPin(snap: Pick<PageSnapshot, "url" | "title">, link: string | null, now: Date): PinRequest {
  return {
    url: snap.url,
    title: snap.title,
    site: siteOf(snap.url),
    pinnedAt: now.toISOString(),
    link,
  };
}

export async function sha256Hex(text: string): Promise<string> {
  const d = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return Array.from(new Uint8Array(d), (b) => b.toString(16).padStart(2, "0")).join("");
}

export async function buildProposal(
  kind: ProposalKind,
  snap: PageSnapshot,
  now: Date,
): Promise<CaptureRequest> {
  if (snap.selection.trim() === "") throw new Error("Select some text on the page first.");
  return {
    kind,
    status: "proposal",
    // Word for word: no trimming, no normalising.
    words: snap.selection,
    wordsSha256: await sha256Hex(snap.selection),
    site: siteOf(snap.url),
    model: snap.model,
    url: snap.url,
    title: snap.title,
    capturedAt: now.toISOString(),
  };
}

export function uploadMeta(source: UploadSource, snap: Pick<PageSnapshot, "url" | "title"> | null, now: Date): UploadMeta {
  return {
    source,
    url: snap?.url ?? null,
    title: snap?.title ?? null,
    capturedAt: now.toISOString(),
    outside: true,
  };
}

export function safeFilename(base: string, ext: string): string {
  const cleaned = base.replace(/[^A-Za-z0-9._-]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 60);
  return `${cleaned || "capture"}${ext}`;
}

export function isPdfUrl(url: string): boolean {
  try {
    return new URL(url).pathname.toLowerCase().endsWith(".pdf");
  } catch {
    return false;
  }
}

/** Plain-text file that records the page with a small header. */
export function pageTextFile(snap: PageSnapshot, now: Date): { blob: Blob; filename: string } {
  const header = `Captured: ${now.toISOString()}\nURL: ${snap.url}\nTitle: ${snap.title}\n\n`;
  const body = snap.text ?? snap.selection;
  return {
    blob: new Blob([header, body], { type: "text/plain" }),
    filename: safeFilename(`${siteOf(snap.url)}-${snap.title}`, ".txt"),
  };
}

export const FOUR_AI_SITES: readonly string[] = [
  "https://claude.ai/new",
  "https://chatgpt.com/",
  "https://gemini.google.com/app",
  "https://grok.com/",
];

/** Hosts of the four chat sites: the only pages we ever type into. */
export const AI_HOSTS: readonly string[] = FOUR_AI_SITES.map((u) => new URL(u).hostname);

export function isAiHost(url: string): boolean {
  return AI_HOSTS.includes(siteOf(url));
}
