<script lang="ts">
  // The Chrome extension's sign-in (F-064.5). The extension opens this page
  // with launchWebAuthFlow; the passkey stays here, on the Portal. One Face ID
  // tap approves exactly what is listed (the server binds the passkey check to
  // this request), then the browser is sent back to the extension with a
  // one-time code it trades for a 15-minute token. Nothing here keeps or
  // shows a secret.
  import { onMount } from 'svelte';
  import AuthFrame from '../lib/AuthFrame.svelte';
  import { extAuthorizeBegin, extAuthorizeFinish, sayError } from '../lib/auth';
  import type { ExtAuthorizeParams, ExtAuthorizeReply } from '../lib/types';
  import { passkeysSupported } from '../lib/webauthn';

  const WHAT: Record<string, string> = {
    capture: 'Pin chats and save selected text as proposals for you to confirm',
    'codex-upload': 'Put pages and files into the Codex, marked as outside data',
    'digest-read': 'Read your digest, tiles, the orient card and ticket status',
  };

  function readParams(): ExtAuthorizeParams | null {
    const q = new URLSearchParams(location.search);
    const keys = ['client_id', 'redirect_uri', 'scope', 'state', 'code_challenge', 'code_challenge_method'] as const;
    const out: Partial<ExtAuthorizeParams> = {};
    for (const k of keys) {
      const v = q.get(k);
      if (!v || v.length > 512) return null;
      out[k] = v;
    }
    return out as ExtAuthorizeParams;
  }

  /** Only ever send the browser to the extension's own address. */
  function ownRedirect(p: ExtAuthorizeParams, url: string): boolean {
    return /^[a-p]{32}$/.test(p.client_id) && url.startsWith(`https://${p.client_id}.chromiumapp.org/`);
  }

  const params = readParams();
  const supported = passkeysSupported();
  let opts = $state<ExtAuthorizeReply | null>(null);
  let busy = $state(false);
  let problem = $state('');
  let done = $state(false);

  async function begin() {
    if (!params) return;
    try {
      opts = await extAuthorizeBegin(params);
    } catch (e) {
      problem = sayError(e);
    }
  }

  onMount(() => {
    void begin();
  });

  async function allow() {
    if (!params || !opts) return;
    busy = true;
    problem = '';
    try {
      const url = await extAuthorizeFinish(params, opts);
      if (!ownRedirect(params, url)) throw new Error('unexpected address');
      done = true;
      location.replace(url);
    } catch (e) {
      problem = sayError(e);
      // a passkey challenge is single use: get a fresh one for the next try
      opts = null;
      void begin();
    } finally {
      busy = false;
    }
  }

  function cancel() {
    if (!params || !opts) return;
    const url = `${params.redirect_uri}?error=access_denied&state=${encodeURIComponent(params.state)}`;
    if (ownRedirect(params, url)) location.replace(url);
  }
</script>

<AuthFrame>
  <h2 class="title">Connect the Chrome extension</h2>
  {#if !params}
    <p class="note" role="alert">
      This page is opened by the FlynnOS extension. Use its Connect button instead.
    </p>
  {:else if done}
    <p role="status">Connected. You can close this window.</p>
  {:else}
    {#if opts}
      <p>The extension will be able to, for 30 minutes:</p>
      <ul class="scopes">
        {#each opts.scopes as s (s)}
          <li>{WHAT[s] ?? s}</li>
        {/each}
      </ul>
      <p class="hint">
        It cannot sign in to the Portal, confirm anything, edit tickets or read your chats. You can
        end it any time under Security. Extension <code>{opts.client_id.slice(0, 8)}</code>.
      </p>
      <div class="actions">
        <button class="btn btn-primary" type="button" disabled={busy} onclick={allow}>
          {busy ? 'Waiting for Face ID' : 'Allow with Face ID'}
        </button>
        <button class="btn btn-quiet" type="button" disabled={busy} onclick={cancel}>Cancel</button>
      </div>
    {:else if !problem}
      <p class="hint" role="status">Checking the request</p>
    {/if}
    {#if !supported}
      <p class="note" role="alert">
        This browser cannot use passkeys here. Open FlynnOS in Chrome at its own https address.
      </p>
    {/if}
    {#if problem}
      <p class="note" role="alert">{problem}</p>
    {/if}
  {/if}
</AuthFrame>

<style>
  .title {
    margin: 0;
    font-size: var(--fs-l, 1.2rem);
  }

  .scopes {
    margin: 0;
    padding-left: 1.2em;
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .note {
    color: var(--needs);
    font-size: var(--fs-s);
  }
</style>
