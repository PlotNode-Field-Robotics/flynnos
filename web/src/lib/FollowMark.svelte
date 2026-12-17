<script lang="ts">
  // "Show me" in the top bar (FT-283; FT-541 audit: no box on every screen).
  // A small pointer appears only while Claude's show is in play on this tab:
  // the page Claude put here (on that screen only), or a page offered while
  // something was mid-edit. It opens a small panel that says what Claude
  // showed, offers Open and Not now for an offer, and Stop following (kept on
  // this device; Settings turns following back on). With following stopped,
  // nothing shows here at all. The label is Claude's text: plain text here,
  // never HTML, already cut and cleaned (followAllowed.ts cleanLabel).
  import Icon from './Icon.svelte';
  import { dismissPending, follow, openPending, pause, screenKey } from './follow.svelte';

  let panel: HTMLElement | undefined = $state();

  // the "showed you" line belongs to the screen it landed on
  const shownHere = $derived(follow.shown && follow.shown.at === screenKey() ? follow.shown : null);
  const words = $derived(
    follow.pending
      ? `Claude showed you ${follow.pending.label}`
      : shownHere
        ? `Claude showed you: ${shownHere.label}`
        : '',
  );
  const active = $derived(!follow.paused && words !== '');

  function close() {
    if (panel?.matches(':popover-open')) panel.hidePopover();
  }

  function open() {
    close();
    openPending();
  }

  function notNow() {
    close();
    dismissPending();
  }

  function stop() {
    close();
    pause();
  }
</script>

<!-- polite live text, not role=status: the screens keep their own status line -->
<p
  class="sr"
  aria-live="polite"
  aria-atomic="true"
  data-testid="follow-said"
  data-follows={follow.paused ? 'off' : follow.active ? 'here' : 'other'}
>{active ? words : ''}</p>
{#if active}
  <button
    class="mark"
    class:offer={follow.pending !== null}
    type="button"
    aria-label={follow.pending ? 'Claude offers a page' : 'Following Claude'}
    title={words}
    popovertarget="follow-panel"
    data-testid="follow-mark"
  >
    <Icon name="follow" />
  </button>
  <div bind:this={panel} id="follow-panel" class="panel" popover="auto" role="region" aria-label="Following Claude">
    <p class="msg">{words}</p>
    <div class="acts">
      {#if follow.pending}
        <button class="btn btn-primary" type="button" onclick={open}>Open</button>
        <button class="btn btn-quiet" type="button" onclick={notNow}>Not now</button>
      {/if}
      <button class="btn" type="button" onclick={stop}>Stop following</button>
    </div>
  </div>
{/if}

<style>
  .mark {
    position: relative;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
    width: 44px;
    height: 44px;
    border: 0;
    border-radius: var(--radius-s);
    background: transparent;
    color: var(--live);
  }

  .mark:hover {
    background: var(--ink-3);
  }

  /* an offer waits: a dot on the pointer (the label says it too) */
  .mark.offer::after {
    content: '';
    position: absolute;
    top: 8px;
    right: 8px;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--live);
  }

  .panel {
    position: fixed;
    inset: auto;
    top: calc(var(--safe-t) + var(--top-h) + var(--sp-1));
    right: var(--sp-3);
    margin: 0;
    width: min(20rem, calc(100vw - 2 * var(--sp-3)));
    padding: var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
    background: var(--ink-2);
    color: var(--text);
    box-shadow: 0 8px 24px var(--scrim);
    font-size: var(--fs-s);
  }

  .msg {
    margin: 0 0 var(--sp-2);
    overflow-wrap: anywhere;
  }

  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-1);
    justify-content: flex-end;
  }

  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
</style>
