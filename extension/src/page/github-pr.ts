// Content script for github.com pull request pages (only registered while the
// user has granted the optional permission). Read-only: it asks the background
// worker for the tickets linked to this PR and shows a small badge. It holds
// no token and writes nothing to GitHub. All text goes in via textContent.

import { parsePrUrl, type PrStatusReply, type PrStatusRequest } from "../github";

const BADGE_ID = "flynnos-sea-badge";

function show(text: string): void {
  let b = document.getElementById(BADGE_ID);
  if (!b) {
    b = document.createElement("div");
    b.id = BADGE_ID;
    b.style.cssText = "position:fixed;right:12px;bottom:12px;z-index:2147483647;max-width:320px;padding:8px 10px;border-radius:8px;background:#1f2328;color:#fff;font:12px/1.4 system-ui,sans-serif;white-space:pre-line";
    document.body.append(b);
  }
  b.textContent = text;
}

function refresh(): void {
  const ref = parsePrUrl(location.href);
  if (!ref) {
    document.getElementById(BADGE_ID)?.remove();
    return;
  }
  const req: PrStatusRequest = { type: "pr-status", repo: ref.repo, pr: ref.pr };
  chrome.runtime.sendMessage(req, (reply: PrStatusReply | undefined) => {
    if (chrome.runtime.lastError || !reply) return show("Sea: no answer from the extension.");
    if (!reply.ok) return show(`Sea: ${reply.message}`);
    if (reply.tickets.length === 0) return show("Sea: no ticket links to this PR.");
    show(reply.tickets.map((t) => `${t.id} [${t.status}] ${t.title}`).join("\n"));
  });
}

refresh();
// GitHub navigates without full page loads.
document.addEventListener("turbo:render", refresh);
