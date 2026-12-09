# FlynnOS Chrome extension

A small Chrome add-on that puts the FlynnOS Portal one click away. It does
nothing until you click something. It never sends a chat message for you and
never reads chats in the background.

## Install (ELI5)

You load it from a folder. The folder updates when you pull from GitHub.

1. Get the code: `git clone` this repo (or `git pull` to update it).
2. In the `extension` folder run: `npm ci --ignore-scripts` then `npm run build`.
   - To point it at your Portal, first create `extension/portal.config.json`
     (it is git-ignored) containing `{"portalOrigin": "https://your-portal-host"}`,
     or run the build with the environment variable `PORTAL_ORIGIN` set to that
     address. Without either, the extension says "Portal not connected".
3. Open `chrome://extensions`, turn on **Developer mode**, press **Load
   unpacked**, and pick the `extension/dist` folder.
4. To update later: `git pull`, `npm run build`, then press the circular
   arrow (**Reload**) on the extension's card.
5. Click the extension's icon, press **Connect**, and tap your passkey on the
   Portal page that opens.

You can also download the built folder from the `extension` workflow run
(artifact `flynnos-extension-unpacked`); that one has the placeholder address
until you rebuild.

## What each button does

Popup (the extension icon):

- **Connect / Disconnect**: sign in to the Portal with your passkey. The popup
  asks the extension's background worker to run the sign-in (a popup would
  close when the sign-in window opens, so the worker does it). The token lasts
  minutes and is forgotten when Chrome closes.
- **Open side panel**: the digest (needs you, due soon) and the tiles, each
  tile with the age of its reading, plus **Upload a file** into the Codex.
- **Pin this chat**: saves this tab's link and title to the Portal, optionally
  linked to a ticket or decision such as `FT-12`.
- **Capture selection as a decision / review proposal**: sends the selected
  text word for word, with the site, the model name if the page shows it, the
  link and the time. It is only a *proposal*; you confirm it in the Portal.
- **Save this page / Save selected text**: puts it in the Codex as outside data.
  A PDF tab cannot be captured directly: save the PDF and use the side
  panel's **Upload a file** (the file chooser lives there because it would
  close the popup). The upload carries no page address, only the file.
- **Orient card / saved snippets**: on claude.ai, chatgpt.com,
  gemini.google.com and grok.com only, types the text into the chat box that
  has focus. It never presses Enter. On any other site, or if the editor will
  not take it, the text goes on your clipboard and the popup says so.
- **Send brief to all four**: copies the brief, then opens claude.ai,
  chatgpt.com, gemini.google.com and grok.com in tabs. You paste it yourself.
  The extension does not drive those sites and does not collect replies.

Options page: shows the Portal address and connection, turns **Sea status on
GitHub pull requests** on or off (Chrome asks for github.com access then), and
manages saved snippets. Snippets are plain text kept in the browser; never put
a password in one.

## Security model

- **Click only.** No background reading. The only automatic piece is the
  optional GitHub badge, and only while you have granted github.com.
- **Smallest permissions.** `activeTab` and `scripting` (the tab you clicked),
  `storage`, `identity` (the sign-in window), `sidePanel`, `clipboardWrite`,
  and one host: the Portal. The Portal address is a build-time value; the
  committed manifest uses `https://portal.example.invalid/*`.
  `https://github.com/*` is *optional* and asked for at run time.
- **Guard.** `npm run guard` fails if permissions, host permissions or
  optional permissions differ from `permissions.allow.json`, if the manifest
  gains content scripts, `externally_connectable`, `sandbox`, `oauth2`, `key`,
  `update_url` or similar, or if the CSP `connect-src` is anything but the
  Portal origin. It runs inside the required `ci` check, so it blocks a merge. To add one, change
  the allowlist in the same PR, where a reviewer sees it.
- **GitHub badge.** Shown in a closed shadow root, lookups are rate-limited per
  tab, and the background worker answers only for the PR on that tab.
- **Token.** Short-lived, scoped (capture, codex-upload, digest-read), held only
  in `chrome.storage.session`, never in a page or content script, sent only to
  the Portal origin with no cookies. The passkey stays on the Portal.
  Revoke it on the Portal security page.
- **No remote code.** Everything is bundled at build time; the extension-page
  CSP is `script-src 'self'` and the only network target is the Portal.
- **Outside data.** Page text and selections are quoted and stored as outside
  data. The extension writes them with `textContent` only (lint bans `innerHTML`).
- **Privacy check.** `npm run privacy` scans the built output for addresses,
  emails, tokens, keys and unexpected hosts.

## For developers

- `npm run check` = typecheck, lint, build, guard, privacy. Tests (`npm test`)
  run on GitHub; see `.github/workflows/extension.yml`.
- `API.md` is the contract the Portal must offer. `src/api/client.ts` is the
  only module that talks to it; `src/api/mock.ts` is the test double.
- `DEPENDENCIES.md` is the dependency budget.
