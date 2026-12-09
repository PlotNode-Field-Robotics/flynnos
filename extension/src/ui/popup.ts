import { capturePageToCodex, captureSelection, captureSelectionToCodex, insertOrientCard, insertSnippet, makeClient, pinThisChat, requestConnect, sendBriefToAllFour, signOut } from "../actions";
import { loadSnippets } from "../snippets";
import { button, connectionState, connectionText, el, run } from "./dom";

async function render(): Promise<void> {
  const app = document.getElementById("app");
  if (!app) return;
  app.replaceChildren();
  const client = makeClient();
  const conn = await connectionState();
  const out = el("p", { id: "out", className: "status" });
  // Read the window id now so the click handler can open the panel synchronously
  // (sidePanel.open needs the user gesture, which an await would lose).
  const windowId = (await chrome.windows.getCurrent()).id;

  app.append(el("h1", { text: "FlynnOS" }), el("p", { className: "status", text: connectionText(conn) }));

  const connRow = el("div", { className: "row" });
  if (conn === "connected") {
    connRow.append(button("Disconnect", async () => { await signOut(); await render(); }));
  } else if (conn === "not-connected") {
    connRow.append(button("Connect", async () => {
      await run(out, async () => { await requestConnect(); await render(); return "Connected."; });
    }));
  }
  connRow.append(button("Open side panel", () => {
    if (windowId === undefined) return;
    void chrome.sidePanel.open({ windowId }).then(() => window.close());
  }), button("Options", () => chrome.runtime.openOptionsPage()));
  app.append(connRow);

  const linkInput = el("input", { type: "text", placeholder: "Link to FT-12 or F-058 (optional)" });
  app.append(el("h2", { text: "This tab" }), linkInput,
    button("Pin this chat", () => run(out, () => pinThisChat(client, linkInput.value))),
    button("Capture selection as a decision proposal", () => run(out, () => captureSelection(client, "decision"))),
    button("Capture selection as a review proposal", () => run(out, () => captureSelection(client, "review"))));

  app.append(el("h2", { text: "Into the Codex (outside data)" }),
    button("Save this page", () => run(out, () => capturePageToCodex(client))),
    button("Save selected text", () => run(out, () => captureSelectionToCodex(client))),
    el("p", { className: "status", text: "To upload a PDF, photo or file, use the side panel (the file chooser would close this popup)." }));

  const snippetBox = el("div", { className: "row" });
  for (const s of await loadSnippets()) {
    snippetBox.append(button(s.name, () => run(out, () => insertSnippet(s.id))));
  }
  app.append(el("h2", { text: "Insert into the chat box (never sent)" }),
    button("Orient card", () => run(out, () => insertOrientCard(client))), snippetBox,
    el("h2", { text: "All four" }),
    button("Send brief to all four", () => run(out, () => sendBriefToAllFour(client))),
    out);
}

void render();
