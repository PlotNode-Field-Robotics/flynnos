// Changing the ticket categories (FT-685). A sub-category's changes and every
// rename are ordinary signed-in changes: a plan, then the apply of that plan,
// through the command route. Adding, hiding or showing an area (a top-level
// category) is the owner's alone, so it goes through the owner step-up: a
// passkey check for exactly that change (lib/auth.ts asOwner).

import { ApiFailure, Unconfirmed, confirmed } from './api';
import { PlanDiffers, asOwner, sayError } from './auth';
import { apply, explain, plan } from './bulk';
import type { Category } from './categories.svelte';

type Op = Record<string, unknown> & { code: string };

const WHY = 'ticket categories, in the Portal';

async function run(op: Op, shown?: string[]): Promise<void> {
  if (!op.code.includes('.')) return asOwner(op, WHY, shown);
  const p = await plan([op], WHY);
  await confirmed(apply(p.planId, WHY));
}

/** Add an area (`home`, with a passkey check) or a sub-category (`home.garden`). */
export const addCategory = (code: string, label: string): Promise<void> => run({ op: 'add_category', code, label });

/**
 * Hide it from every picker. Hiding an area hides what is under it too, so it
 * takes the record ids the person was shown (the area's and its
 * sub-categories'): a plan for any others is dropped (`PlanDiffers`).
 * Tickets keep their category.
 */
export const hideCategory = (code: string, shown?: string[]): Promise<void> => run({ op: 'archive_category', code }, shown);

/** Show a hidden one again: that one alone. */
export const showCategory = (code: string): Promise<void> => run({ op: 'unarchive_category', code });

/** Change the name people read. The code stays, so no ticket changes. */
export async function renameCategory(c: Category, label: string): Promise<void> {
  const p = await plan([{ op: 'update', id: c.id, expected_version: c.v, set: { label } }], WHY);
  await confirmed(apply(p.planId, WHY));
}

/** What went wrong, in plain words. */
export function sayCategory(e: unknown): string {
  if (e instanceof DOMException) return sayError(e);
  if (e instanceof Unconfirmed) return 'No clear answer came back, so it is not known if this was done. Look at the list before you try again.';
  if (e instanceof PlanDiffers) return 'The list changed, so nothing was hidden. Look at what would be hidden now.';
  if (e instanceof ApiFailure) {
    // the passkey answer was not accepted, or too many tries
    if (e.status === 429 || (e.status === 401 && e.code === 'failed')) return sayError(e);
    if (e.code === 'conflict') return 'This category changed since the page was read. Nothing was changed. Try again.';
    if (e.code === 'plan_expired' || e.code === 'plan_not_found') return 'That took too long. Nothing was changed. Try again.';
    if (e.problems.length > 0) return `FlynnOS said no: ${e.problems.join('; ')}. Nothing was changed.`;
  }
  return explain(e);
}
