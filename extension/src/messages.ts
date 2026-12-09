// Messages that go to the service worker, and who may send them.

export interface ConnectRequest {
  type: "connect";
}
export type ConnectReply = { ok: true } | { ok: false; message: string };

/**
 * True only for a page of this extension itself (popup, side panel, options).
 * The options page opens in a tab, so `sender.tab` may be set; what matters is
 * that the sender id is ours and its URL is under chrome-extension://<our id>/
 * (a content script carries the web page's URL, and we expose no
 * web_accessible_resources, so a web page cannot frame our pages).
 */
export function isOwnExtensionPage(
  sender: { id?: string; url?: string; tab?: unknown },
  extensionId: string,
): boolean {
  return (
    sender.id === extensionId &&
    typeof sender.url === "string" &&
    sender.url.startsWith(`chrome-extension://${extensionId}/`)
  );
}
