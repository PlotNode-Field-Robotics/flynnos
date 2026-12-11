<script lang="ts">
  // The "following Claude" marker (FT-283): always visible while signed in, so
  // Flynn can see that Claude may put a page on this tab, with a one-tap Pause
  // (kept on this device). When a show moved the tab it says what Claude
  // showed; when it did not move (something was mid-edit) it offers Open.
  // The label is Claude's text: plain text here, never HTML, already cut and
  // cleaned (followAllowed.ts cleanLabel).
  import { onMount } from 'svelte';
  import { dismissPending, follow, openPending, pause, resume, screenKey, startFollow } from './follow.svelte';

  onMount(startFollow);

  // the "showed you" line belongs to the screen it landed on
  const shownHere = $derived(follow.shown && follow.shown.at === screenKey() ? follow.shown : null);
  const state = $derived(
    follow.paused ? 'Not following Claude' : follow.active ? 'Following Claude' : 'Following Claude in another tab',
  );
</script>

<section class="follow" class:off={follow.paused} aria-label="Following Claude">
  <!-- polite live text, not role=status: the screens keep their own status line -->
  <div class="line" aria-live="polite" aria-atomic="true">
    <span class="dot" aria-hidden="true"></span>
    <span class="state">{state}</span>
    {#if follow.pending}
      <span class="msg">Claude showed you {follow.pending.label}</span>
    {:else if shownHere}
      <span class="msg">Claude showed you: {shownHere.label}</span>
    {/if}
  </div>
  <div class="acts">
    {#if follow.pending}
      <button class="btn btn-primary" type="button" onclick={openPending}>Open</button>
      <button class="btn btn-quiet" type="button" onclick={dismissPending}>Not now</button>
    {/if}
    {#if follow.paused}
      <button class="btn" type="button" onclick={resume}>Resume</button>
    {:else}
      <button class="btn" type="button" onclick={pause}>Pause</button>
    {/if}
  </div>
</section>

<style>
  .follow {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    flex: 1 1 auto;
    min-width: 0;
    padding: var(--sp-1) var(--sp-1) var(--sp-1) var(--sp-3);
    border: 1px solid var(--live);
    border-radius: var(--radius);
    background: var(--live-soft);
    font-size: var(--fs-s);
  }

  .follow.off {
    border-color: var(--line-strong);
    background: var(--ink-2);
  }

  .line {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
    min-width: 0;
  }

  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--live);
  }

  .off .dot {
    background: var(--text-faint);
  }

  .state {
    font-weight: 600;
  }

  .msg {
    color: var(--text-dim);
    overflow-wrap: anywhere;
  }

  .acts {
    display: flex;
    gap: var(--sp-1);
    margin-left: auto;
  }
</style>
