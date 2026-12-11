---
id: capture
kind: web-screen
summary: Capture: one box, one press, with an offline queue that sends in order when the server is back
spec_hash: 13881b28a3e509ad
---

# capture

Capture a thought: the **+** at the top right of every signed-in screen opens the Capture dialog in the middle of the screen, over a dimmed Portal. One text box, then a choice of where it goes: **Ticket (idea)** (an idea in the inbox, through the same capture path and queue as below) and **Note** (shown disabled: "Notes come in stage 4"). The choices come from one small registry (`web/src/lib/capture.svelte.ts`), so a new target is one entry there. **Save** or Enter files it; Shift+Enter is a new line.

The Capture page, at `/capture`, still works and holds what waits or was refused (the dialog links to it). One text box and one button, **Capture it** (Enter works too on a keyboard). It never asks what kind of thing it is: the capture goes to the inbox and is filed later. A subject is one line, up to 500 characters.

Every press puts the capture on this device first, then sends it to `POST /api/v1/capture` with an idempotency key made for it. If the server answers, the page says `Captured as FT-n`. If it answers 200 with `replayed` (the same key was filed before), that counts as sent: `Already captured`. Nothing is filed twice, because every retry carries the same key. The key logic is shared with the Capture card in Search (a try that may have gone through keeps its key for a retry of the same text).

When the server cannot be reached (offline, a 5xx, too many requests) or the session has ended, the capture stays in a queue kept in the browser's own IndexedDB database (separate from the search index). The page shows `Waiting to send (N)` with the texts and says why. The queue is sent oldest first, one at a time, each with its original key; a capture is never sent ahead of an older one. It is tried again when the browser comes back online, after a short wait, when you press **Send now**, and on the next sign-in. The queue survives a reload and closing the browser. If the browser cannot keep it (no IndexedDB), the page says so.

If the server refuses a capture (any 4xx other than "sign in", a 409 included: it means nothing was written), it is shown under `Refused (N)` with the reason and kept, and it does not hold back the ones after it. **Edit** takes it back into the box (it gets a new key when sent again); **Discard** throws it away.

Being signed out by the server does not clear the queue (unlike the search index): every Portal session is Flynn, the one principal, and the queued text is his own; the queue is only shown or sent while signed in. Signing out on purpose does, but only after a warning on the Security page that N unsent captures will be lost, with a Cancel button.

Only capture is queued: nothing risky is ever queued. No person records are involved.

Why: a thought should be one press from safe, wherever you are, even with no signal; and a capture must land once, in order, and never be lost silently or doubled. Every action has a visible button (touch first).
