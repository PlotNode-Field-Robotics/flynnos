// Notifications (FT-541 audit): the bell at the bottom of the side menu lists
// every waiting thing as its own row, Home Assistant-style. These are the same
// real answers that used to make the "N need a look" line and the badge beside
// Home: power changes waiting for Flynn's Face ID (/approvals), items waiting
// on Flynn (/home/digest needs_flynn), ARCADE saying it needs a look and
// devices that are down (/home/health). Nothing here is made up (RL-16): with
// no answer yet there are no rows and no count.

import { approvalHref } from './approvals';
import { light } from './light.svelte';
import { needs } from './needs.svelte';
import { isCleared } from './noticeClear.svelte';
import { proposalWords, RULES_HASH } from './proposal';
import { hrefFor, itemHref } from './router.svelte';
import type { NeedsRow } from './types';

const DEVICE_DOWN = new Set(['down', 'key_failed']);

/** The centred Notifications box on a big screen (a phone opens the Notifications page instead). */
export const noticesOpen = $state({ box: false });

export interface Notice {
  /** Unique among the rows. */
  key: string;
  title: string;
  detail: string;
  href: string;
  /** How the row opens: an item in place, a screen in place, or a full page load (the approval page has its own page rules). */
  open: { item: string } | { view: string } | 'page';
  /** The waiting item itself, for the rows he can act on (FT-2022). */
  item?: NeedsRow;
  /** A row that cannot be cleared: it goes when what it names is decided. */
  fixed?: boolean;
}

/** Every waiting thing, one row each: approvals first, then items waiting on Flynn, then machines. */
export function notices(): Notice[] {
  const rows: Notice[] = [];
  for (const a of needs.pending) {
    rows.push({
      key: `approval:${a.id}`,
      title: a.summary || 'A power change',
      detail: `Waits for your Face ID${needs.thisDevice ? '' : ' on the iPhone set up for approvals'}`,
      href: approvalHref(a.id),
      open: 'page',
    });
  }
  const proposals = light.digest?.proposals;
  if (proposals) {
    rows.push({ key: 'proposals', title: proposalWords(proposals), detail: '', href: hrefFor('home') + RULES_HASH, open: { view: 'home' }, fixed: true });
  }
  const waiting = light.digest?.needs_flynn;
  for (const r of waiting?.rows ?? []) {
    rows.push({
      key: `item:${r.id}`,
      title: r.title ? `${r.id} ${r.title}` : r.id,
      detail: r.ask ?? (r.asked ? 'Answer this question' : `Waiting on you (${r.kind})`),
      item: r,
      href: itemHref(r.id),
      open: { item: r.id },
    });
  }
  const more = unlisted(waiting);
  if (more > 0) {
    rows.push({
      key: 'item:more',
      title: `${more} more waiting on you`,
      detail: 'All of them on Work',
      href: hrefFor('work'),
      open: { view: 'work' },
    });
  }
  const health = light.health;
  if (health?.arcade.state === 'needs') {
    rows.push({
      key: 'arcade',
      title: 'ARCADE needs a look',
      detail: health.arcade.why.join('; '),
      href: hrefFor('home'),
      open: { view: 'home' },
    });
  }
  for (const d of health?.devices.targets ?? []) {
    if (!DEVICE_DOWN.has(d.state)) continue;
    // its waiting question is its one row (FT-1798)
    if (waiting?.rows.some((r) => r.title?.endsWith(`(up:${d.id})`))) continue;
    rows.push({
      key: `device:${d.id}`,
      title: `${d.name}: ${d.word}`,
      detail: d.why ?? 'A device needs a look',
      href: hrefFor('home'),
      open: { view: 'home' },
    });
  }
  return rows;
}

/** What the digest counts but does not list. Its total leaves out the cleared rows. */
function unlisted(waiting: { total: number; rows: NeedsRow[] } | undefined): number {
  return Math.max(0, (waiting?.total ?? 0) - (waiting?.rows.filter((r) => !r.cleared).length ?? 0));
}

/** What the list says with no rows: nothing waits only when the last look really read both answers. */
export function noRowsText(): string {
  if (light.failed) return 'Could not check. Something may be waiting.';
  if (!light.digest || !light.health) return 'Checking.';
  return 'Nothing waiting.';
}

/**
 * The number on the bell and in the tab title: the rows not cleared, counting
 * the ones the digest names but does not list unless "more" was cleared.
 */
export function noticeCount(): number {
  const rows = notices().filter((n) => !isCleared(n));
  const listed = rows.filter((n) => n.key !== 'item:more').length;
  const more = rows.length > listed;
  return listed + (more ? unlisted(light.digest?.needs_flynn) : 0);
}
