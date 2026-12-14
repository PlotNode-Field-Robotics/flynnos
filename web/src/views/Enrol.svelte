<script lang="ts">
  // /enrol: make a passkey from a one-time link. The link lives in the URL
  // fragment (after the #), which the browser never sends to any server. This
  // page reads it once, removes it from the address bar and history entry, and
  // keeps it in memory only. It goes to exactly one place: the body of the two
  // enrol calls (lib/auth.ts). It is never logged, stored or shown.
  import { onMount } from 'svelte';
  import AuthFrame from '../lib/AuthFrame.svelte';
  import { enrol, sayError } from '../lib/auth';
  import { goTo, navigate } from '../lib/router.svelte';
  import { checkSession, status } from '../lib/status.svelte';
  import { passkeysSupported } from '../lib/webauthn';

  /** What a link looks like: letters, digits, dash, underscore. */
  const LINK = /^[A-Za-z0-9_-]{8,200}$/;

  let link: string | null = null; // not reactive on purpose: never rendered
  let found = $state<'checking' | 'yes' | 'none' | 'malformed'>('checking');
  let label = $state('This device');
  let busy = $state(false);
  let done = $state(false);
  let problem = $state('');
  const supported = passkeysSupported();

  /** Read the fragment, clear it from this history entry, check its shape. */
  function readFragment() {
    const raw = location.hash.slice(1);
    // remove the fragment from this history entry before anything else runs
    if (location.hash) history.replaceState(history.state, '', location.pathname + location.search);
    // a # change alone (a link pasted into this tab) is a new link: start fresh
    problem = '';
    if (!raw) {
      // an empty change after we cleared it ourselves must not forget a link we hold
      if (!link) found = 'none';
    } else if (!LINK.test(raw)) {
      link = null;
      found = 'malformed';
    } else {
      link = raw;
      found = 'yes';
    }
  }

  onMount(readFragment);

  async function go(e: SubmitEvent) {
    e.preventDefault();
    if (!link || busy) return;
    const name = label.trim();
    if (!name) {
      problem = 'Give this device a name first.';
      return;
    }
    busy = true;
    problem = '';
    try {
      await enrol(link, name);
      link = null; // used up
      done = true;
      await checkSession(); // the cookie is set
      const to = status.returnTo;
      status.returnTo = null;
      goTo(to);
    } catch (err) {
      problem = sayError(err);
    } finally {
      busy = false;
    }
  }
</script>

<svelte:window onhashchange={readFragment} />

<AuthFrame>
  <h2 class="title">Make a passkey on this device</h2>
  {#if status.auth === 'signed_in' && !done}
    <p class="hint" role="status">
      You are already signed in here, so this link was not used. To add a passkey for another
      device, open Security, then Add a passkey. To recover after losing a device, the owner makes
      a recovery link, and you open it on a signed-out device.
    </p>
    <button class="btn btn-primary" type="button" onclick={() => navigate('security')}>
      Open Security
    </button>
  {:else if found === 'yes'}
    <form class="form" onsubmit={go}>
      <label class="field">
        <span>Name this device</span>
        <input
          type="text"
          bind:value={label}
          maxlength="40"
          autocomplete="off"
          autocapitalize="words"
          required
        />
      </label>
      <button class="btn btn-primary" type="submit" disabled={busy}>
        {busy ? 'Waiting for your passkey' : 'Make the passkey'}
      </button>
    </form>
    {#if !supported}
      <p class="note" role="alert">
        This browser cannot make passkeys here. Open the link in Safari or Chrome at its https
        address.
      </p>
    {/if}
    <p class="hint">
      This uses Face ID, Touch ID, a fingerprint or a security key. The link works once. If the owner made it a recovery link,
      finishing it signs out every other device and may remove the old passkeys.
    </p>
  {:else if found === 'checking'}
    <p class="hint" role="status">Reading the link</p>
  {:else}
    <p class="note" role="alert">
      {found === 'malformed'
        ? 'This link is not shaped like an enrol link. It may have been cut short when it was copied.'
        : 'This page needs a one-time link from the owner. Open the whole link, including the part after the #.'}
    </p>
    <p class="hint">
      The owner makes one at the server (<code>flynnosd owner portal-enrol-link</code>, with
      <code>--recovery</code> to get back in). The link is gone from the address bar once this page
      has read it, so reloading needs the link again.
    </p>
  {/if}
  {#if problem}
    <p class="note" role="alert">{problem}</p>
  {/if}
  <button class="btn btn-quiet" type="button" onclick={() => navigate('signin')}>
    Back to sign in
  </button>
</AuthFrame>

<style>
  .title {
    font-size: var(--fs-l);
  }

  .form {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    width: 100%;
    text-align: left;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  input {
    min-height: 48px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-2);
    color: var(--text);
    /* 16px so iOS does not zoom on focus */
    font-size: max(16px, 1rem);
  }

  .form .btn {
    min-height: 52px;
  }

  .note {
    color: var(--needs);
    font-size: var(--fs-s);
  }

  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
    text-align: left;
  }

  code {
    font-family: var(--font-mono);
    color: var(--text);
    overflow-wrap: anywhere;
  }
</style>
