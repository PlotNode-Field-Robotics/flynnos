// Idempotency keys for captures, shared by everything that files one (the
// Find card and the Capture screen's queue).
//
// A key is made once per capture. When a try may have been filed (no answer
// came back), its key is remembered by the text it carried: trying the same
// text again reuses the key, so the server can say "already captured" instead
// of filing it twice. Other text gets a new key, and `maybeFiled` lets the
// screen warn that the earlier try may have gone through.

/** The longest subject the server takes, in characters. */
export const MAX_SUBJECT = 80;
/** The longest quick note the server takes from Capture, in characters (FT-864). */
export const MAX_CAPTURE_NOTE = 2000;

/** The keys of tries that may have been filed, by the text they carried. */
const uncertain = $state<Record<string, string>>({});

/** A fresh key. */
export function newKey(): string {
  return `portal-cap-${crypto.randomUUID()}`;
}

/** The key to send this text with: the one of an uncertain earlier try, else a new one. */
export function keyFor(text: string): string {
  return uncertain[text] ?? newKey();
}

/** A try with this key may have been filed: a retry of the same text must reuse it. */
export function markUncertain(text: string, key: string) {
  uncertain[text] = key;
}

/** The server answered (or the queue took the key over): nothing is uncertain for this text. */
export function settle(text: string) {
  delete uncertain[text];
}

/** The text of an earlier uncertain try that is not `text`, if any (to warn about). */
export function maybeFiled(text: string): string | null {
  return Object.keys(uncertain).find((t) => t !== text) ?? null;
}
