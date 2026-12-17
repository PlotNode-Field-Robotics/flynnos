// What each button does. Every function runs because the user clicked, on the
// tab they clicked on (activeTab), and reports a plain sentence back.

import { chromeSessionStore, clearToken, connect } from "./auth";
import { HttpPortalClient } from "./api/client";
import type { ConnectReply } from "./messages";
import { PortalError, type PortalClient, type ProposalKind } from "./api/types";
import { FOUR_AI_SITES, buildPin, isAiHost, buildProposal, isCapturableUrl, isPdfUrl, normalizeLink, pageTextFile, uploadMeta, type PageSnapshot } from "./capture";
import { portalConfig } from "./config";
import { insertIntoFocused, readPage } from "./page/inject";
import { loadSnippets } from "./snippets";

export function makeClient(): PortalClient {
  return new HttpPortalClient({ origin: portalConfig().origin, store: chromeSessionStore() });
}

async function activeTab(): Promise<chrome.tabs.Tab> {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  if (!tab?.id || !isCapturableUrl(tab.url)) {
    throw new Error("Open a normal web page tab first (chrome:// pages cannot be used).");
  }
  return tab;
}

async function snapshot(wantText: boolean): Promise<{ tab: chrome.tabs.Tab; snap: PageSnapshot }> {
  const tab = await activeTab();
  const [res] = await chrome.scripting.executeScript({
    target: { tabId: tab.id! },
    func: readPage,
    args: [wantText],
  });
  if (!res?.result) throw new Error("Could not read the page.");
  return { tab, snap: res.result };
}

export function describeError(e: unknown): string {
  if (e instanceof PortalError) {
    if (e.code === "not-configured") return "Portal not connected: this build has no Portal address yet.";
    if (e.code === "not-connected") return "Portal not connected. Press Connect.";
    return e.message;
  }
  return e instanceof Error ? e.message : String(e);
}

export async function signIn(): Promise<void> {
  const { origin } = portalConfig();
  if (!origin) throw new PortalError("not-configured", "This build has no Portal address yet.");
  await connect(origin, {
    store: chromeSessionStore(),
    clientId: chrome.runtime.id,
    redirectUri: chrome.identity.getRedirectURL(),
    launch: (url) => chrome.identity.launchWebAuthFlow({ url, interactive: true }),
    fetchFn: fetch,
  });
}

/** Ask the service worker to run sign-in (the popup cannot outlive the window). */
export async function requestConnect(): Promise<void> {
  const reply = (await chrome.runtime.sendMessage({ type: "connect" })) as ConnectReply | undefined;
  if (!reply) throw new PortalError("not-connected", "The extension did not answer; try again.");
  if (!reply.ok) throw new Error(reply.message);
}

export async function signOut(): Promise<void> {
  await clearToken(chromeSessionStore());
}

export async function pinThisChat(client: PortalClient, linkInput: string): Promise<string> {
  const link = normalizeLink(linkInput);
  const { snap } = await snapshot(false);
  const res = await client.pin(buildPin(snap, link, new Date()));
  return `Pinned "${snap.title}" (${res.id}).`;
}

export async function captureSelection(client: PortalClient, kind: ProposalKind): Promise<string> {
  const { snap } = await snapshot(false);
  const req = await buildProposal(kind, snap, new Date());
  const res = await client.capture(req);
  return `Sent as a ${kind} proposal (${res.id}). Confirm it in the Portal.`;
}

export async function capturePageToCodex(client: PortalClient): Promise<string> {
  const { tab, snap } = await snapshot(true);
  const now = new Date();
  if (isPdfUrl(tab.url!)) {
    throw new Error("A PDF tab cannot be captured directly. Save the PDF, then use Upload a file in the side panel.");
  }
  const { blob, filename } = pageTextFile(snap, now);
  const res = await client.upload(blob, filename, uploadMeta("page", snap, now));
  return `Page saved to the Codex as outside data (${res.blob.slice(0, 15)}...).`;
}

export async function captureSelectionToCodex(client: PortalClient): Promise<string> {
  const { snap } = await snapshot(false);
  if (snap.selection.trim() === "") throw new Error("Select some text on the page first.");
  const now = new Date();
  const { blob, filename } = pageTextFile({ ...snap, text: snap.selection }, now);
  const res = await client.upload(blob, filename, uploadMeta("selection", snap, now));
  return `Selection saved to the Codex as outside data (${res.blob.slice(0, 15)}...).`;
}

export async function uploadChosenFile(client: PortalClient, file: File): Promise<string> {
  // Provenance is the file itself: no tab URL or title is attached.
  const res = await client.upload(file, file.name, uploadMeta("file", null, new Date()));
  return `${file.name} saved to the Codex as outside data (${res.blob.slice(0, 15)}...).`;
}

/** Put text on the clipboard. Must run in a user gesture in a page of ours. */
export async function copyToClipboard(text: string): Promise<void> {
  await navigator.clipboard.writeText(text);
}

/**
 * Insert into the focused chat box, never send. Only on the four AI chat
 * hosts; anywhere else (and when the editor refuses) the text goes on the
 * clipboard and we say so.
 */
export async function insertText(text: string): Promise<string> {
  const tab = await activeTab();
  if (!isAiHost(tab.url!)) {
    await copyToClipboard(text);
    return "Not an AI chat site, so nothing was typed. It is on your clipboard; paste it yourself.";
  }
  let inserted: boolean;
  try {
    const [res] = await chrome.scripting.executeScript({
      target: { tabId: tab.id! },
      func: insertIntoFocused,
      args: [text],
    });
    inserted = res?.result === true;
  } catch {
    inserted = false;
  }
  if (inserted) return "Inserted. Nothing was sent: you press Enter.";
  await copyToClipboard(text);
  return "Could not type into that page, so it is on your clipboard. Paste it yourself.";
}

export async function insertOrientCard(client: PortalClient): Promise<string> {
  const card = await client.orientCard();
  return insertText(card.text);
}

export async function insertSnippet(id: string): Promise<string> {
  const s = (await loadSnippets()).find((x) => x.id === id);
  if (!s) throw new Error("That snippet is gone.");
  return insertText(s.text);
}

/** Clipboard first (needs the click), then four tabs. Never touches the sites. */
export async function sendBriefToAllFour(client: PortalClient): Promise<string> {
  const brief = await client.briefText();
  await copyToClipboard(brief.text);
  for (const url of FOUR_AI_SITES) {
    await chrome.tabs.create({ url, active: false });
  }
  return "Brief is on your clipboard and four chat tabs are open. Paste it into each; replies stay on those sites.";
}
