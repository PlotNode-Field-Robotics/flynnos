// The Capture dialog (FT-541 audit): one box, then a choice of where it goes.
// The choices come from this registry, one entry per target, so a new target
// (a note, once notes have a store) is one entry here and the dialog is not
// touched. A target with `disabled` is shown, greyed, with its reason.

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
}

export const CAPTURE_TARGETS: CaptureTarget[] = [
  {
    id: 'note',
    label: 'Note',
    icon: 'notes',
    hint: 'A note of your own',
    // notes have no store until stage 4 (the Notes screen says the same)
    disabled: 'Notes come in stage 4',
  },
  {
    id: 'ticket',
    label: 'Ticket (idea)',
    icon: 'tickets',
    hint: 'An idea ticket in the inbox; Claude files it later',
    // the existing capture path (POST /api/v1/capture makes an idea), through
    // the offline queue: with no connection it waits on this device and goes
    // later, in order, with its own key (captureQueue.svelte.ts)
    save: submit,
    sent: (id, replayed) => (replayed ? 'Already captured.' : `Captured${id ? ` as ${id}` : ''}, an idea ticket in the inbox.`),
  },
];

/** The first target that can be picked. */
export function firstTarget(): CaptureTarget | undefined {
  return CAPTURE_TARGETS.find((t) => !t.disabled && t.save);
}

/** Whether the Capture dialog is open. */
export const capturing = $state({ open: false });

export function openCapture() {
  capturing.open = true;
}
