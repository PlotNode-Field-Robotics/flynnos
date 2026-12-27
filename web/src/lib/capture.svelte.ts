// The Capture dialog (FT-541 audit): one box, then a choice of where it goes.
// The choices come from this registry, one entry per target, so a new target
// is one entry here and the dialog is not
// touched. A target with `disabled` is shown, greyed, with its reason.

import { MAX_CAPTURE_NOTE, MAX_SUBJECT } from './captureKeys.svelte';
import { submit, type Outcome } from './captureQueue.svelte';

export interface CaptureTarget {
  /** Stable id: `data-capture-target`, and the choice remembered while the dialog is open. */
  id: string;
  label: string;
  /** A name in lib/Icon.svelte. */
  icon: string;
  /** One line under the label. */
  hint: string;
  /** Why it cannot be picked yet; set, the choice is shown disabled with this hint. */
  disabled?: string;
  /** How to save the text. Absent only on a disabled target. */
  save?: (text: string) => Promise<Outcome>;
  /** Words for a save that reached the server. */
  sent?: (id: string | null, replayed: boolean) => string;
  /** The longest text it takes, in characters (default MAX_SUBJECT, an idea's one line). */
  max?: number;
  /** Picked when the dialog opens. */
  default?: boolean;
}

export const CAPTURE_TARGETS: CaptureTarget[] = [
  {
    id: 'note',
    label: 'Note',
    icon: 'notes',
    hint: 'A note of your own, on Notes',
    // a quick note through the same capture path and offline queue (FT-864):
    // the text becomes the note's body, written as Flynn's
    save: (text) => submit(text, 'note'),
    sent: (id, replayed) => (replayed ? 'Already saved.' : `Saved${id ? ` as ${id}` : ''}, a note on Notes.`),
    max: MAX_CAPTURE_NOTE,
  },
  {
    id: 'ticket',
    label: 'Ticket (idea)',
    icon: 'tickets',
    hint: 'An idea ticket in the inbox; Claude files it later',
    // the existing capture path (POST /api/v1/capture makes an idea), through
    // the offline queue: with no connection it waits on this device and goes
    // later, in order, with its own key (captureQueue.svelte.ts)
    // an idea's subject is one line (the server refuses a break or a tab)
    save: (text) => submit(text.replace(/\s*[\r\n\t]+\s*/g, ' ')),
    sent: (id, replayed) => (replayed ? 'Already captured.' : `Captured${id ? ` as ${id}` : ''}, an idea ticket in the inbox.`),
    // the idea stays what Capture picks first (F-085)
    default: true,
  },
];

/** The target picked when the dialog opens: the default one, else the first that can be picked. */
export function firstTarget(): CaptureTarget | undefined {
  const open = CAPTURE_TARGETS.filter((t) => !t.disabled && t.save);
  return open.find((t) => t.default) ?? open[0];
}

/** The longest text a target takes. */
export function maxFor(t: CaptureTarget | undefined): number {
  return t?.max ?? MAX_SUBJECT;
}

/** Whether the Capture dialog is open. */
export const capturing = $state({ open: false });

export function openCapture() {
  capturing.open = true;
}
