// Tiny DOM helper. Text only ever goes in through textContent.

import { chromeSessionStore, loadToken } from "../auth";
import { portalConfig } from "../config";
import { describeError } from "../actions";

export function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: { className?: string; id?: string; type?: string; placeholder?: string; text?: string } = {},
  children: (Node | null)[] = [],
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  const { text, ...rest } = props;
  Object.assign(node, rest);
  if (text !== undefined) node.textContent = text;
  for (const c of children) if (c) node.append(c);
  return node;
}

export function button(label: string, onClick: () => void | Promise<void>, id?: string): HTMLButtonElement {
  const b = el("button", { text: label, type: "button", ...(id ? { id } : {}) });
  b.addEventListener("click", () => {
    void onClick();
  });
  return b;
}

export type Connection = "not-configured" | "not-connected" | "connected";

export async function connectionState(): Promise<Connection> {
  if (!portalConfig().origin) return "not-configured";
  return (await loadToken(chromeSessionStore())) ? "connected" : "not-connected";
}

export function connectionText(c: Connection): string {
  switch (c) {
    case "not-configured":
      return "Portal not connected: this build has no Portal address yet (see the README).";
    case "not-connected":
      return "Portal not connected. Press Connect to sign in with your passkey.";
    case "connected":
      return "Portal connected (token lives in memory only).";
  }
}

/** Run an action, showing the plain-sentence result or the error in `out`. */
export async function run(out: HTMLElement, fn: () => Promise<string>): Promise<void> {
  out.className = "status";
  out.textContent = "Working...";
  try {
    out.textContent = await fn();
  } catch (e) {
    out.className = "status error";
    out.textContent = describeError(e);
  }
}
