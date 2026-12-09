// Functions passed to chrome.scripting.executeScript({ func }) on the tab the
// user clicked on. They are serialised and run in the page, so each must be
// self-contained (no imports, no closures). They return plain data only.

import type { PageSnapshot } from "../capture";

/** Read the selection, URL, title and (best effort) the visible model name. */
export function readPage(wantText: boolean): PageSnapshot {
  const host = location.hostname;
  // Best-effort selectors for a model name that is visible on the page.
  // When none match we send null: a model name is never guessed.
  const selectors: Record<string, string[]> = {
    "claude.ai": ['[data-testid="model-selector-dropdown"]'],
    "chatgpt.com": ['[data-testid="model-switcher-dropdown-button"]'],
    "gemini.google.com": ["bard-mode-switcher button", '[data-test-id="bard-mode-menu-button"]'],
    "grok.com": ['button[aria-label*="odel"]'],
  };
  let model: string | null = null;
  for (const sel of selectors[host] ?? []) {
    const t = document.querySelector(sel)?.textContent?.trim();
    if (t) {
      model = t.slice(0, 80);
      break;
    }
  }
  return {
    url: location.href,
    title: document.title,
    selection: String(window.getSelection() ?? ""),
    model,
    text: wantText ? document.body?.innerText ?? "" : null,
  };
}

/**
 * Put text into the element that has focus. Never presses Enter or clicks
 * send. Returns false when there is nothing safe to type into, so the caller
 * falls back to the clipboard.
 */
export function insertIntoFocused(text: string): boolean {
  let el: Element | null = document.activeElement;
  // Step into same-origin shadow roots only; closed or cross-origin ones stay out.
  while (el && (el as HTMLElement).shadowRoot?.activeElement) {
    el = (el as HTMLElement).shadowRoot!.activeElement;
  }
  if (!el) return false;
  if (el instanceof HTMLTextAreaElement || el instanceof HTMLInputElement) {
    if (el instanceof HTMLInputElement && !["text", "search", ""].includes(el.type)) return false;
    if (el.readOnly || el.disabled) return false;
    const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    const setter = Object.getOwnPropertyDescriptor(proto, "value")?.set;
    const start = el.selectionStart ?? el.value.length;
    const end = el.selectionEnd ?? el.value.length;
    const next = el.value.slice(0, start) + text + el.value.slice(end);
    if (setter) setter.call(el, next);
    else el.value = next;
    el.selectionStart = el.selectionEnd = start + text.length;
    el.dispatchEvent(new Event("input", { bubbles: true }));
    return true;
  }
  if (el instanceof HTMLElement && el.isContentEditable) {
    // execCommand is the path rich editors (ProseMirror and friends) listen to.
    return document.execCommand("insertText", false, text);
  }
  return false;
}
