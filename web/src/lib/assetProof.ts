// Seeing an asset's hidden values (FT-2012): a fresh passkey check for exactly
// these assets at these versions, then their serial, plate and VIN. Nothing is
// kept here: the caller holds the answer only while it is on screen.

import { postJson } from './api';
import type { RequestOptionsReply } from './types';
import { getAssertion, passkeysSupported } from './webauthn';

export interface Hidden {
  id: string;
  /** It moved on since the page read it: no values. */
  changed?: boolean;
  serial?: string | null;
  plate?: string | null;
  vin?: string | null;
}

export async function reveal(assets: { id: string; version: string }[]): Promise<Hidden[]> {
  if (!passkeysSupported()) throw new DOMException('no passkeys here', 'NotSupportedError');
  const b = await postJson<{ step_up: RequestOptionsReply }>('/owner/reveal/begin', { assets });
  const out = await getAssertion(b.step_up);
  const done = await postJson<{ assets: Hidden[] }>('/owner/reveal/finish', {
    assets,
    assertion: { challenge_id: b.step_up.challenge_id, ...out },
  });
  return done.assets;
}
