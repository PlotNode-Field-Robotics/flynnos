// Answering a question (FT-1262). Only the owner writes an answer (RL-56), so
// the Portal asks for a fresh passkey check (Face ID / Touch ID) bound to this
// question, the version shown and the exact answer text (a choice or his own
// words, FT-1940), through the owner step-up (lib/auth.ts asOwner).

import { ApiFailure, Unconfirmed } from './api';
import { asOwner, sayError } from './auth';

const WHY = 'Flynn answered a question in the Portal';

/** The longest answer the server takes (the question kind's `answer` field). */
export const MAX_ANSWER = 8192;

/** Answer `id` (shown at `version`) with exactly this text. */
export function answerQuestion(id: string, version: string, text: string): Promise<void> {
  return asOwner({ op: 'answer', id, expected_version: version, answer: text }, WHY);
}

/** What went wrong, in plain words. Always says nothing was answered unless it cannot know. */
export function sayAnswer(e: unknown): string {
  if (e instanceof Unconfirmed) {
    return 'No clear reply came back, so it is not known if the answer was saved. Reload the question before you try again.';
  }
  if (e instanceof ApiFailure) {
    if (e.code === 'sign_in_required') return 'You are signed out. Nothing was answered.';
    // a Portal session that was not opened with a passkey has none to check
    if (e.status === 403 && e.code === 'reauth_required') {
      return 'This Portal session was not opened with a passkey, so it cannot answer. Sign out, sign in with Face ID / Touch ID, then try again. Nothing was answered.';
    }
    if (e.status === 409 || e.code === 'conflict') {
      return 'This question changed since you opened it. It is reloaded; look again, then pick and answer. Nothing was answered.';
    }
    if (e.status === 404 && e.code === 'plan_not_found') return 'The check took too long and was dropped. Pick and answer again. Nothing was answered.';
    if (e.status === 422 || e.code === 'not_permitted') {
      const said = e.problems.map((p) => p.replace(/[.\s]+$/, '')).join('; ');
      return said ? `The server refused it: ${said}. Nothing was answered.` : 'The server refused that answer. Nothing was answered.';
    }
    if (e.status === 401 || e.status === 429) return sayError(e);
    return `The server said no (${e.status}). Nothing was answered.`;
  }
  return sayError(e);
}
