<script lang="ts">
  // The look shared by the screens that need no session: sign-in and enrol.
  // The moving floor is decoration only (it shows no value and never delays
  // anything); it stops under reduced motion (base.css).
  import type { Snippet } from 'svelte';
  import { deviceClear } from './deviceClear.svelte';

  let { children }: { children: Snippet } = $props();
</script>

<main class="screen" id="main">
  <div class="floor" aria-hidden="true"></div>
  <div class="horizon" aria-hidden="true"></div>
  <section class="card">
    <h1 class="mark">FlynnOS</h1>
    {#if deviceClear.failed}
      <p class="left" role="alert">
        Saved copies could not be removed from this device. Reload to try again, or clear this
        site's data in the browser.
      </p>
    {/if}
    {@render children()}
  </section>
</main>

<style>
  .screen {
    position: relative;
    min-height: 100dvh;
    display: grid;
    place-items: center;
    overflow: hidden;
    padding: calc(var(--safe-t) + var(--sp-4)) var(--sp-4) calc(var(--safe-b) + var(--sp-4));
    background: radial-gradient(120% 80% at 50% 0%, var(--ink-glow) 0%, var(--ink) 60%);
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
    padding: var(--sp-5) 0;
    text-align: center;
    width: 100%;
    max-width: 380px;
  }

  .left {
    color: var(--needs);
    font-size: var(--fs-s);
  }

  .mark {
    font-size: 2.125rem;
    letter-spacing: 0.04em;
    font-weight: 700;
    text-shadow: 0 0 22px var(--live-soft);
  }

  @keyframes drift {
    to {
      background-position: 0 56px;
    }
  }
</style>
