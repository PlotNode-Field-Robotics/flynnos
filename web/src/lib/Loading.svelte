<script lang="ts">
  // The loading screen and the sign-in page are one screen. The sign-in
  // button is there from the first paint; the animation is decoration only
  // (it shows no value and never delays anything).
  import { status } from './status.svelte';

  let { onenter }: { onenter: () => void } = $props();
  let pressed = $state(false);

  const line = $derived(
    status.auth === 'checking'
      ? 'Checking the door'
      : status.auth === 'signed_out'
        ? 'Signed out'
        : status.auth === 'unreachable'
          ? 'Cannot reach the server'
          : 'Signed in',
  );
</script>

<main class="screen">
  <div class="floor" aria-hidden="true"></div>
  <div class="horizon" aria-hidden="true"></div>
  <section class="card">
    <h1 class="mark">FlynnOS</h1>
    <p class="state" role="status" aria-live="polite" data-auth={status.auth}>
      <span class="pulse" aria-hidden="true"></span>{line}
    </p>
    <div class="actions">
      <button class="btn btn-primary" type="button" onclick={() => (pressed = true)}>
        Sign in with a passkey
      </button>
      <button class="btn btn-quiet" type="button" onclick={onenter}>Open the empty shell</button>
    </div>
    {#if pressed}
      <p class="note" role="alert">
        Passkey sign-in is not built yet; it arrives with the next stage. Until then nothing
        personal is shown anywhere.
      </p>
    {/if}
  </section>
</main>

<style>
  .screen {
    position: relative;
    min-height: 100dvh;
    display: grid;
    place-items: center;
    overflow: hidden;
    background: radial-gradient(120% 80% at 50% 0%, #10161f 0%, var(--ink) 60%);
  }

  /* a perspective floor of lines drifting toward the viewer */
  .floor {
    position: absolute;
    left: -50%;
    right: -50%;
    bottom: 0;
    height: 55%;
    background-image:
      linear-gradient(var(--live-soft) 1px, transparent 1px),
      linear-gradient(90deg, var(--live-soft) 1px, transparent 1px);
    background-size: 56px 56px;
    transform: perspective(380px) rotateX(62deg);
    transform-origin: 50% 100%;
    mask-image: linear-gradient(to top, #000 10%, transparent 90%);
    animation: drift 3.2s linear infinite;
  }

  .horizon {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 55%;
    height: 1px;
    background: linear-gradient(90deg, transparent, var(--live), transparent);
    opacity: 0.55;
  }

  .card {
    position: relative;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--sp-4);
    padding: var(--sp-5);
    text-align: center;
    max-width: 360px;
  }

  .mark {
    font-size: 34px;
    letter-spacing: 0.04em;
    font-weight: 700;
    text-shadow: 0 0 22px var(--live-soft);
  }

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

  .note {
    color: var(--needs);
    font-size: var(--fs-s);
  }

  @keyframes drift {
    to {
      background-position: 0 56px;
    }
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
