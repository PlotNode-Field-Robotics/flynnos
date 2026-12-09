import { describeError, makeClient, requestConnect, uploadChosenFile } from "../actions";
import type { Digest } from "../api/types";
import { button, connectionState, connectionText, el } from "./dom";

export function ageText(asOf: string, now: number = Date.now()): string {
  const t = Date.parse(asOf);
  if (Number.isNaN(t)) return "age unknown";
  const s = Math.max(0, Math.round((now - t) / 1000));
  if (s < 90) return `${s}s old`;
  if (s < 5400) return `${Math.round(s / 60)}m old`;
  if (s < 129600) return `${Math.round(s / 3600)}h old`;
  return `${Math.round(s / 86400)}d old`;
}

function list(title: string, items: { id: string; title: string }[]): Node {
  const box = el("section", {}, [el("h2", { text: title })]);
  if (items.length === 0) {
    box.append(el("p", { className: "status", text: "Nothing." }));
    return box;
  }
  const ul = el("ul");
  for (const i of items) ul.append(el("li", { text: `${i.id}: ${i.title}` }));
  box.append(ul);
  return box;
}

function renderDigest(d: Digest): Node {
  const wrap = el("div", {}, [
    el("p", { className: "status", text: `Digest from the Portal, ${ageText(d.generatedAt)}.` }),
    list("Needs Flynn", d.needsFlynn),
    list("Due soon", d.dueSoon),
  ]);
  const tiles = el("section", {}, [el("h2", { text: "Tiles" })]);
  if (d.tiles.length === 0) tiles.append(el("p", { className: "status", text: "No tiles yet." }));
  const grid = el("div", { className: "tiles" });
  for (const t of d.tiles) {
    grid.append(el("div", { className: "tile" }, [
      el("div", { className: "tile-label", text: t.label }),
      el("div", { className: "tile-value", text: t.value }),
      el("div", { className: "tile-age", text: ageText(t.asOf) }),
    ]));
  }
  tiles.append(grid);
  wrap.append(tiles);
  return wrap;
}

function uploadSection(): Node {
  // Lives here, not in the popup: the file chooser closes a popup.
  const out = el("p", { className: "status" });
  const file = el("input", { type: "file" });
  return el("section", {}, [
    el("h2", { text: "Upload a file into the Codex (outside data)" }),
    file,
    button("Upload", async () => {
      const f = file.files?.[0];
      if (!f) { out.textContent = "Choose a file first."; return; }
      out.className = "status";
      out.textContent = "Working...";
      try { out.textContent = await uploadChosenFile(makeClient(), f); } catch (e) {
        out.className = "status error";
        out.textContent = describeError(e);
      }
    }),
    out,
  ]);
}

async function render(): Promise<void> {
  const app = document.getElementById("app");
  if (!app) return;
  app.replaceChildren(el("h1", { text: "FlynnOS" }));
  const conn = await connectionState();
  app.append(el("p", { className: "status", text: connectionText(conn) }));
  if (conn === "not-connected") {
    app.append(button("Connect", async () => {
      try { await requestConnect(); await render(); } catch (e) {
        app.append(el("p", { className: "status error", text: describeError(e) }));
      }
    }));
  }
  if (conn !== "connected") return; // honest empty state: no placeholder data
  app.append(button("Refresh", render), uploadSection());
  try {
    app.append(renderDigest(await makeClient().digest()));
  } catch (e) {
    app.append(el("p", { className: "status error", text: describeError(e) }));
  }
}

void render();
