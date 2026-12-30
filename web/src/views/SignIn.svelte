<script lang="ts">
  // The sign-in page. The passkey button shows as soon as the session check has
  // answered: during a slow check a signed-in person is not asked to sign in
  // (FT-2010). A check with no answer after CHECK_WAIT shows the button anyway,
  // so a hung server never leaves the page with no way on.
  // Sign-in is discoverable: nobody types a name; the phone offers the passkey
  // it holds for this site and asks for Face ID.
  import { onMount } from 'svelte';
  import AuthFrame from '../lib/AuthFrame.svelte';
  import OfflineShelf from '../lib/OfflineShelf.svelte';
  import { sayError, signIn } from '../lib/auth';
  import { checkSession, status } from '../lib/status.svelte';
  import { passkeysSupported } from '../lib/webauthn';

  let busy = $state(false);
  let problem = $state('');
  const supported = passkeysSupported();

  const CHECK_WAIT = 6000;
  let waited = $state(false);
  onMount(() => {
    const t = setTimeout(() => (waited = true), CHECK_WAIT);
    return () => clearTimeout(t);
  });

  const line = $derived(
    status.auth === 'checking'
      ? 'Checking the door'
      : status.auth === 'signed_out'
        ? 'Signed out'
        : status.auth === 'unreachable'
          ? 'Cannot reach the server'
          : 'Signed in',
  );

  async function go() {
    busy = true;
    problem = '';
    try {
      await signIn();
      // the cookie is set; ask who we are, and the app moves on by itself
      await checkSession();
    } catch (e) {
      problem = sayError(e);
    } finally {
      busy = false;
    }
  }
</script>

<AuthFrame>
  <p class="state" role="status" aria-live="polite" data-auth={status.auth}>
    <span class="pulse" aria-hidden="true"></span>{line}
  </p>
  <div class="actions">
    {#if status.auth !== 'checking' || waited}
      <button class="btn btn-primary" type="button" disabled={busy} onclick={go}>
        {busy ? 'Waiting for your passkey' : 'Sign in with a passkey'}
      </button>
    {/if}
    {#if status.auth === 'unreachable'}
      <button class="btn" type="button" onclick={() => void checkSession()}>Try again</button>
    {/if}
  </div>
  {#if !supported}
    <p class="note" role="alert">
      This browser cannot use passkeys here. Open FlynnOS in Safari or Chrome at its own https
      address.
    </p>
  {/if}
  {#if problem}
    <p class="note" role="alert">{problem}</p>
  {/if}
  {#if status.auth === 'unreachable'}
    <!-- offline reading (C8): the Codex articles this device kept, read-only -->
    <OfflineShelf />
  {/if}
  <details class="help">
    <summary>Lost your device, or never signed in here?</summary>
    <div class="body">
      <p>
        Only the owner at the server can start a way in. They make a one-time link there (the
        command is <code>flynnosd owner portal-enrol-link</code>; add <code>--recovery</code> to
        get back in), and you open that link on the device you want to use.
      </p>
      <p>
        A recovery link signs out every other device and, unless the owner asks to keep them,
        removes the old passkeys, so a lost device stops working. The link works once and lasts 15
        minutes. It never approves anything by itself.
      </p>
    </div>
  </details>
</AuthFrame>

<style>
  .state {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .pulse {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--text-faint);
  }

  /* the cyan glow means "live": only while a real check is in flight */
  .state[data-auth='checking'] .pulse {
    background: var(--live);
    animation: glow 1.1s ease-in-out infinite alternate;
  }

  .state[data-auth='unreachable'] .pulse {
    background: var(--down);
  }

  .actions {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    width: 100%;
  }

  .actions .btn {
    min-height: 52px;
  }

  .note {
    color: var(--needs);
    font-size: var(--fs-s);
  }

  .help {
    width: 100%;
    text-align: left;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  summary {
    min-height: 44px;
    display: flex;
    align-items: center;
    cursor: pointer;
  }

  .body {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding-bottom: var(--sp-3);
  }

  code {
    font-family: var(--font-mono);
    color: var(--text);
    overflow-wrap: anywhere;
  }

  @keyframes glow {
    from {
      opacity: 0.35;
    }
    to {
      opacity: 1;
    }
  }
</style>
