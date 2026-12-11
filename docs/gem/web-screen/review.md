---
id: review
kind: web-screen
summary: Review: one stack of unconfirmed guesses and proposals, swipe or tap to confirm, reject or ask
spec_hash: 237140c54fd66b7f
---

# review

One stack of things nobody has verified yet, at `/review` (All screens, then Review; or Go to Review in the palette). One card at a time. **Swipe right to confirm, left to reject, up to ask.** Every swipe has a visible button of the same name (44 px, touch first), and the arrow keys do the same on a keyboard (right, left, up; `y`, `n` and `a` also work). A short drag springs back and decides nothing.

Only unverified facts and proposals come here, never routine agent writes (F-057.1). Today that means the unconfirmed assets: an asset an agent imported or guessed at, with who proposed it and, if someone assessed it, how sure they were and why. The stack is built from a list of providers on the server, so the two later kinds are more entries in that list and need no new screen: Home Assistant link suggestions (stage 10) and adopt-a-sticker proposals (stage 12). People records never appear.

What a card shows is text from the server: title, a few plain facts (type, make, model), a short note, who proposed it and the assessment. A serial number, plate or id in another system is never sent. Most sure first; cards you have asked about go last.

## The three decisions

- **Confirm.** The asset is real and its details are right. It is the same `confirm` op the tools use, so the ledger's own rule holds: it takes the confirm only for a guess assessed at 0.9 or more, or from the owner (CLU `AS-002`). When it refuses, the page says so in plain words, keeps the card, and writes nothing. (Whether a signed-in Portal session should count as the owner for this is open; see the ticket.)
- **Reject.** The `ignore` op: not something to track. The optional note box is the reason; without one the reason is "Rejected in the Review stack". It stays stored and stays out of plain reads.
- **Ask.** Leaves a comment on the item that starts "Question from Flynn (Review stack)", with the note box as the question (a plain default when empty). Agents read it with the item. It changes nothing else: the card goes to the end of the stack marked "Asked, waiting for an answer", and comes back in order when an agent changes the item.

Each confirm and reject is recorded as Flynn on the Portal with the reason, like every Portal write (the writer comes from the passkey session alone). A decision on a card that changed since you looked answers 409 and writes nothing; the page says so and shows the latest.

**Undo.** After a confirm or reject, an Undo button puts it back, using the receipt of that write (the ledger's own undo, which works for 15 minutes and only for the same writer). An ask is a comment and has no undo.

## The routes behind it

Signed-in session only, like every route but health and build; an agent token is refused. Writes also need the same-origin check.

- `GET /api/v1/review`: `{"head", "total", "asked", "items": [...]}`, at most 100 cards; `total` counts all.
- `POST /api/v1/review/act`: `{"id", "action": "confirm" | "reject" | "ask" | "undo", "expected_version", "idempotency_key", "reason"?, "question"?, "receipt"?}` and nothing else. `confirm` and `reject` need `id` and `expected_version` (the `v` of the card); `ask` needs `id`; `undo` needs `receipt` and no `id`. Confirm, reject and undo are planned and applied in one request through the same runner as `/api/v1/command`. The answer carries `action`, `id` and the write's `receipt`. A stale version is 409 `conflict`; a rule refusal keeps the ledger's own error and problems.

Why: a guess that waits unseen is worth nothing, and a pile of routine writes to approve is a chore nobody does; this is the short list that is worth a thumb.
