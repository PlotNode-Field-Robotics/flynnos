import { requestConnect, signOut, describeError } from "../actions";
import { GITHUB_ORIGIN_PATTERN } from "../github";
import { portalConfig } from "../config";
import { addSnippet, deleteSnippet, loadSnippets } from "../snippets";
import { button, connectionState, connectionText, el } from "./dom";

async function render(): Promise<void> {
  const app = document.getElementById("app");
  if (!app) return;
  app.replaceChildren(el("h1", { text: "FlynnOS options" }));
  const msg = el("p", { className: "status" });
  const say = (t: string, err = false) => { msg.className = err ? "status error" : "status"; msg.textContent = t; };

  const { origin } = portalConfig();
  const conn = await connectionState();
  app.append(
    el("h2", { text: "Portal" }),
    el("p", { className: "status", text: origin ? `Portal address (set at build): ${origin}` : "No Portal address in this build. Build with PORTAL_ORIGIN or portal.config.json (see the README), then Reload." }),
    el("p", { className: "status", text: connectionText(conn) }),
  );
  if (conn === "not-connected") app.append(button("Connect", async () => { try { await requestConnect(); await render(); } catch (e) { say(describeError(e), true); } }));
  if (conn === "connected") app.append(button("Disconnect", async () => { await signOut(); await render(); }));

  const hasGh = await chrome.permissions.contains({ origins: [GITHUB_ORIGIN_PATTERN] });
  app.append(el("h2", { text: "Sea status on GitHub pull requests" }),
    el("p", { className: "status", text: hasGh ? "On: GitHub access granted. Read-only." : "Off. Turning it on asks Chrome for access to github.com." }));
  app.append(hasGh
    ? button("Turn off", async () => { await chrome.permissions.remove({ origins: [GITHUB_ORIGIN_PATTERN] }); await render(); })
    : button("Turn on", async () => {
        const ok = await chrome.permissions.request({ origins: [GITHUB_ORIGIN_PATTERN] });
        if (!ok) say("GitHub access was not granted.", true);
        else await render();
      }));

  app.append(el("h2", { text: "Saved snippets (inserted, never sent)" }));
  const ul = el("ul");
  for (const s of await loadSnippets()) {
    ul.append(el("li", {}, [el("span", { text: s.name + " " }), button("Delete", async () => { await deleteSnippet(s.id); await render(); })]));
  }
  const name = el("input", { type: "text", placeholder: "Name" });
  const text = el("textarea", { placeholder: "Text to insert. Never put a password or token here." });
  app.append(ul, name, text, button("Save snippet", async () => {
    try { await addSnippet(name.value, text.value); await render(); } catch (e) { say(describeError(e), true); }
  }), msg);
}

void render();
