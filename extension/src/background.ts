// Service worker. It does two small things, both opt-in:
//  1. Registers the GitHub PR content script only while the user has granted
//     the optional github.com permission.
//  2. Answers that content script's read-only status questions, because the
//     token lives here and never in a page.
// It never reads tabs on its own and never acts without a click or a grant.

import { describeError, makeClient, signIn } from "./actions";
import { isOwnExtensionPage, type ConnectReply } from "./messages";
import { GITHUB_ORIGIN_PATTERN, GITHUB_SCRIPT_ID, parsePrUrl, type PrStatusReply, type PrStatusRequest } from "./github";

async function syncGithubScript(): Promise<void> {
  const granted = await chrome.permissions.contains({ origins: [GITHUB_ORIGIN_PATTERN] });
  const existing = await chrome.scripting.getRegisteredContentScripts({ ids: [GITHUB_SCRIPT_ID] });
  if (granted && existing.length === 0) {
    await chrome.scripting.registerContentScripts([
      { id: GITHUB_SCRIPT_ID, matches: ["https://github.com/*/*/pull/*"], js: ["github-pr.js"], runAt: "document_idle", persistAcrossSessions: true },
    ]);
  } else if (!granted && existing.length > 0) {
    await chrome.scripting.unregisterContentScripts({ ids: [GITHUB_SCRIPT_ID] });
  }
}

chrome.runtime.onInstalled.addListener(() => void syncGithubScript());
chrome.runtime.onStartup.addListener(() => void syncGithubScript());
chrome.permissions.onAdded.addListener(() => void syncGithubScript());
chrome.permissions.onRemoved.addListener(() => void syncGithubScript());

function isPrRequest(m: unknown): m is PrStatusRequest {
  const r = m as Partial<PrStatusRequest> | null;
  return !!r && r.type === "pr-status" && typeof r.repo === "string" && typeof r.pr === "number";
}

// Sign-in runs here: launchWebAuthFlow closes a popup, but not this worker.
chrome.runtime.onMessage.addListener((message: unknown, sender, sendResponse: (r: ConnectReply) => void) => {
  if ((message as { type?: unknown } | null)?.type !== "connect") return false;
  if (!isOwnExtensionPage(sender, chrome.runtime.id)) {
    sendResponse({ ok: false, message: "Refused." });
    return false;
  }
  signIn()
    .then(() => sendResponse({ ok: true }))
    .catch((e: unknown) => sendResponse({ ok: false, message: describeError(e) }));
  return true;
});

// One status lookup per tab at most every few seconds.
const MIN_GAP_MS = 3000;
const lastLookup = new Map<number, number>();

chrome.runtime.onMessage.addListener((message: unknown, sender, sendResponse: (r: PrStatusReply) => void) => {
  if (!isPrRequest(message)) return false;
  // Only our own GitHub content script, on a real PR page, and only for that page's PR.
  const ref = sender.tab?.url ? parsePrUrl(sender.tab.url) : null;
  if (sender.id !== chrome.runtime.id || !ref || ref.repo !== message.repo || ref.pr !== message.pr) {
    sendResponse({ ok: false, message: "Refused." });
    return false;
  }
  const tabId = sender.tab?.id ?? -1;
  const now = Date.now();
  if (now - (lastLookup.get(tabId) ?? 0) < MIN_GAP_MS) {
    sendResponse({ ok: false, message: "Too many lookups; try again in a moment.", retryable: true });
    return false;
  }
  lastLookup.set(tabId, now);
  makeClient()
    .prStatus(message.repo, message.pr)
    .then((r) => sendResponse({ ok: true, tickets: r.tickets }))
    .catch((e: unknown) => sendResponse({ ok: false, message: describeError(e) }));
  return true; // reply is async
});

chrome.tabs.onRemoved.addListener((tabId) => lastLookup.delete(tabId));
