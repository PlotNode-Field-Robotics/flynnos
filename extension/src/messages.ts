// Messages that go to the service worker, and who may send them.

export interface ConnectRequest {
  type: "connect";
}
export type ConnectReply = { ok: true } | { ok: false; message: string };

/**
 * True only for a page of this extension itself (popup, side panel, options):
 * the sender id is ours, it is not a tab (so not a content script), and its
 * URL is under chrome-extension://<our id>/.
 */
export function isOwnExtensionPage(
  sender: { id?: string; tab?: unknown; url?: string },
  extensionId: string,
): boolean {
  return (
    sender.id === extensionId &&
    !sender.tab &&
    typeof sender.url === "string" &&
    sender.url.startsWith(`chrome-extension://${extensionId}/`)
  );
}
