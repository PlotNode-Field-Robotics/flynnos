// Content script for github.com pull request pages (only registered while the
// user has granted the optional permission). Read-only: it asks the background
// worker for the tickets linked to this PR and shows a small badge. It holds
// no token and writes nothing to GitHub. The badge lives in a closed shadow
// root so the page cannot read or restyle it, and all text goes in via
// textContent. Lookups are debounced and cached so navigation cannot spam.

import { parsePrUrl, type PrStatusReply, type PrStatusRequest } from "../github";

const HOST_ID = "flynnos-sea-badge";
const DEBOUNCE_MS = 600;
const CACHE_MS = 30_000;
const RETRY_MS = 3200; // just past the worker's 3 s gap
let retried = false;

let box: HTMLElement | null = null;
let timer: ReturnType<typeof setTimeout> | undefined;
let cache: { key: string; at: number; text: string } | null = null;

function badge(): HTMLElement {
  if (box?.isConnected) return box;
  const host = document.createElement("div");
  host.id = HOST_ID;
  const root = host.attachShadow({ mode: "closed" });
  const style = document.createElement("style");
  style.textContent =
    ".b{position:fixed;right:12px;bottom:12px;z-index:2147483647;max-width:320px;padding:8px 10px;border-radius:8px;background:#1f2328;color:#fff;font:12px/1.4 system-ui,sans-serif;white-space:pre-line}";
  box = document.createElement("div");
  box.className = "b";
  root.append(style, box);
  document.body.append(host);
  return box;
}

function show(text: string): void {
  badge().textContent = text;
}

function lookup(): void {
  const ref = parsePrUrl(location.href);
  if (!ref) {
    document.getElementById(HOST_ID)?.remove();
    box = null;
    return;
  }
  const key = `${ref.repo}#${ref.pr}`;
  if (cache && cache.key === key && Date.now() - cache.at < CACHE_MS) {
    show(cache.text);
    return;
  }
  const req: PrStatusRequest = { type: "pr-status", repo: ref.repo, pr: ref.pr };
  chrome.runtime.sendMessage(req, (reply: PrStatusReply | undefined) => {
    if (chrome.runtime.lastError || !reply) return show("Sea: no answer from the extension.");
    if (!reply.ok) {
      if (reply.retryable && !retried) {
        retried = true;
        show("Sea: checking...");
        clearTimeout(timer);
        timer = setTimeout(lookup, RETRY_MS);
        return;
      }
      return show(`Sea: ${reply.message}`);
    }
    const text = reply.tickets.length === 0
      ? "Sea: no ticket links to this PR."
      : reply.tickets.map((t) => `${t.id} [${t.status}] ${t.title}`).join("\n");
    cache = { key, at: Date.now(), text };
    show(text);
  });
}

function schedule(): void {
  retried = false;
  clearTimeout(timer);
  timer = setTimeout(lookup, DEBOUNCE_MS);
}

schedule();
// GitHub navigates without full page loads.
document.addEventListener("turbo:render", schedule);
