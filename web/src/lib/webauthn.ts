// WebAuthn glue: base64url in and out, and the two browser calls. Written by
// hand (no library): the server sends the JSON form of the options, and these
// few lines turn it into what navigator.credentials wants. We do not use
// PublicKeyCredential.parse*FromJSON because older Safari lacks it.

import type {
  CreationOptionsReply,
  CredentialDescriptorJSON,
  RequestOptionsReply,
} from './types';

export function b64urlToBytes(s: string): Uint8Array<ArrayBuffer> {
  const pad = '='.repeat((4 - (s.length % 4)) % 4);
  const bin = atob(s.replace(/-/g, '+').replace(/_/g, '/') + pad);
  const out = new Uint8Array(new ArrayBuffer(bin.length));
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

export function bytesToB64url(buf: ArrayBuffer): string {
  const bytes = new Uint8Array(buf);
  let bin = '';
  for (const b of bytes) bin += String.fromCharCode(b);
  return btoa(bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

/** Can this browser make and use passkeys at all? */
export function passkeysSupported(): boolean {
  return (
    typeof window !== 'undefined' &&
    window.isSecureContext &&
    typeof PublicKeyCredential !== 'undefined' &&
    !!navigator.credentials
  );
}

function descriptors(list: CredentialDescriptorJSON[] | undefined): PublicKeyCredentialDescriptor[] {
  return (list ?? []).map((d) => ({ type: d.type, id: b64urlToBytes(d.id) }));
}

/** What a passkey check sends back, every byte string base64url. */
export interface AssertionOut {
  credential_id: string;
  authenticator_data: string;
  client_data_json: string;
  signature: string;
}

/** What a new passkey sends back. */
export interface AttestationOut {
  client_data_json: string;
  attestation_object: string;
}

/**
 * Ask for a passkey check. An empty allow list means a discoverable
 * credential: the phone offers the passkey it holds for this site.
 */
export async function getAssertion(opts: RequestOptionsReply): Promise<AssertionOut> {
  if (!passkeysSupported()) throw new DOMException('no passkeys here', 'NotSupportedError');
  const p = opts.publicKey;
  const allow = descriptors(p.allowCredentials);
  const cred = await navigator.credentials.get({
    publicKey: {
      challenge: b64urlToBytes(p.challenge),
      rpId: p.rpId,
      timeout: p.timeout,
      userVerification: p.userVerification,
      ...(allow.length > 0 ? { allowCredentials: allow } : {}),
    },
  });
  if (!(cred instanceof PublicKeyCredential) || !(cred.response instanceof AuthenticatorAssertionResponse)) {
    throw new DOMException('no credential', 'NotAllowedError');
  }
  const r = cred.response;
  return {
    credential_id: bytesToB64url(cred.rawId),
    authenticator_data: bytesToB64url(r.authenticatorData),
    client_data_json: bytesToB64url(r.clientDataJSON),
    signature: bytesToB64url(r.signature),
  };
}

/** Make a new passkey (enrol, or add another). */
export async function createAttestation(opts: CreationOptionsReply): Promise<AttestationOut> {
  if (!passkeysSupported()) throw new DOMException('no passkeys here', 'NotSupportedError');
  const p = opts.publicKey;
  const exclude = descriptors(p.excludeCredentials);
  const cred = await navigator.credentials.create({
    publicKey: {
      rp: p.rp,
      user: {
        id: b64urlToBytes(p.user.id),
        name: p.user.name,
        displayName: p.user.displayName,
      },
      challenge: b64urlToBytes(p.challenge),
      pubKeyCredParams: p.pubKeyCredParams,
      timeout: p.timeout,
      attestation: p.attestation,
      authenticatorSelection: p.authenticatorSelection,
      ...(exclude.length > 0 ? { excludeCredentials: exclude } : {}),
    },
  });
  if (!(cred instanceof PublicKeyCredential) || !(cred.response instanceof AuthenticatorAttestationResponse)) {
    throw new DOMException('no credential', 'NotAllowedError');
  }
  const r = cred.response;
  return {
    client_data_json: bytesToB64url(r.clientDataJSON),
    attestation_object: bytesToB64url(r.attestationObject),
  };
}
