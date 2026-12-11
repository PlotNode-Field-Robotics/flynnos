// The waiting approvals (Portal stage 11, FT-318; shown as Notifications rows): how many agent-proposed
// power changes wait for Flynn's Face ID. Fetched when signed in and on every
// change notice (the server sends `changed("approval")` when the approval
// store moves). Real values only: no count is shown until the server says one.

import { listApprovals } from './approvals';
import type { PendingApproval } from './types';

export const needs = $state<{ count: number; first: string | null; thisDevice: boolean; pending: PendingApproval[] }>({
  count: 0,
  first: null,
  thisDevice: false,
  pending: [],
});

let inFlight = false;

export async function refreshNeeds() {
  if (inFlight) return;
  inFlight = true;
  try {
    const l = await listApprovals();
    needs.count = l.pending.length;
    needs.first = l.pending[0]?.id ?? null;
    needs.pending = l.pending;
    needs.thisDevice = l.device.this_device;
  } catch {
    // unreachable or signed out: keep the last answer (the session check
    // handles signing out)
  } finally {
    inFlight = false;
  }
}
