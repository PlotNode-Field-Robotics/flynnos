// The epics a ticket can sit under, as every epic pick list offers them (the
// New ticket form and a ticket's Links tab).

import type { IndexItem } from './localIndex.svelte';
import { isOpen } from './tickets';

const numberOf = (id: string): number => Number(id.slice('FT-'.length));

/** Open epics (FT-n), the highest number first: FT-688 comes before FT-69. */
export function openEpics(items: readonly IndexItem[]): IndexItem[] {
  return items.filter((i) => i.kind === 'epic' && /^FT-\d+$/.test(i.id) && isOpen(i)).sort((a, b) => numberOf(b.id) - numberOf(a.id));
}

/** The epics whose id or title has every word typed, in the same order; the picked one always stays. */
export function matchEpics(epics: readonly IndexItem[], typed: string, picked: string): IndexItem[] {
  const words = typed.toLowerCase().split(/\s+/).filter(Boolean);
  return epics.filter((e) => e.id === picked || words.every((w) => `${e.id} ${e.title}`.toLowerCase().includes(w)));
}
