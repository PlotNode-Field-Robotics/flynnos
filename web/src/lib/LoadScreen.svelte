<script lang="ts">
  // The boot screen: a port of the old Mac PORTAL load screen (FT-52). The
  // block art, the rule, the tagline, the check lines, the progress bar and
  // the footer. Pure text and CSS (no image, no inline script or style: CSP).
  // Screen readers get the one label; everything drawn is hidden from them.
  import { BOOT_ART, BOOT_SMALL, FOOTER, TAGLINE, spaced } from './loadArt';
  import { checks, progress } from './boot.svelte';

  const list = $derived(checks());
  const pct = $derived(progress(list));
  const MARK = { ok: '[ ok ]', pending: '[ .. ]', fail: '[fail]', skipped: '[ -- ]' } as const;
</script>

<div class="boot" role="status" aria-label="Loading FlynnOS" data-testid="load-screen">
  <div class="inner" aria-hidden="true">
    <pre class="art big" data-testid="boot-art">{BOOT_ART.join('\n')}</pre>
    <pre class="art small" data-testid="boot-small">{BOOT_SMALL}</pre>
    <div class="rule"><span class="a"></span><span class="m"></span><span class="a"></span></div>
    <p class="tag">{spaced(TAGLINE)}</p>
    <ul class="checks" data-testid="boot-checks">
      {#each list as c (c.id)}
        <li class={c.state} data-check={c.id} data-state={c.state}>
          <span class="mark">{MARK[c.state]}</span>
          <span class="label">{c.label}</span>
          <span class="dots">{'.'.repeat(80)}</span>
          <span class="detail">{c.detail}</span>
        </li>
      {/each}
    </ul>
    <div class="bar" data-p={pct} data-testid="boot-bar">
      <span class="empty">{'─'.repeat(80)}</span>
      <span class="full">{'━'.repeat(80)}</span>
    </div>
  </div>
  <p class="foot" aria-hidden="true">{FOOTER}</p>
</div>

<style>
  .boot {
    --fs: 0.8125rem;
    --cell-w: calc(var(--fs) * 0.6);
    --cell-h: calc(var(--fs) * 1.25);
    position: fixed;
    inset: 0;
    z-index: 100;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: var(--sp-4);
    padding: var(--sp-4);
    overflow: hidden;
    background-color: var(--ink);
    /* the faint dot grid: a point every 6 columns and 3 rows */
    background-image: radial-gradient(circle at 50% 50%, var(--line-strong) 0 1px, transparent 1.5px);
    background-size: calc(var(--cell-w) * 6) calc(var(--cell-h) * 3);
    font-family: var(--font-mono);
    font-size: var(--fs);
    line-height: 1.25;
    color: var(--text);
    user-select: none;
    touch-action: manipulation;
  }

  .inner {
    width: min(63ch, 100%);
    display: flex;
    flex-direction: column;
    align-items: center;
  }

  pre {
    margin: 0;
    font: inherit;
    white-space: pre;
  }

  .art {
    color: var(--live);
    font-weight: 700;
    line-height: 1.05;
    /* the soft neon glow */
    text-shadow:
      0 0 3px color-mix(in srgb, var(--live) 70%, transparent),
      0 0 12px color-mix(in srgb, var(--live) 45%, transparent);
  }
  .small {
    display: block;
    font-size: 1.6em;
    letter-spacing: 0.1em;
  }
  .big {
    display: none;
  }

  /* 63 columns of art need about 640 px; narrower screens get the small line */
  @media (min-width: 640px) {
    .boot {
      --fs: clamp(0.625rem, 1.6vw, 1rem);
    }
    .big {
      display: block;
    }
    .small {
      display: none;
    }
  }

  .rule {
    display: flex;
    width: min(71ch, 100%);
    margin-top: 1.2em;
  }
  .rule span {
    height: 0;
    border-top: 1px solid var(--live);
    box-shadow: 0 0 6px color-mix(in srgb, var(--live) 50%, transparent);
  }
  .rule .a {
    flex: 2 1 0;
  }
  /* amber in the middle fifth */
  .rule .m {
    flex: 1 1 0;
    border-top-color: var(--needs);
    box-shadow: 0 0 6px color-mix(in srgb, var(--needs) 50%, transparent);
  }
  .tag {
    margin: 1.4em 0 0;
    color: var(--needs);
    font-weight: 700;
    letter-spacing: 0;
    white-space: pre;
    text-shadow: 0 0 10px color-mix(in srgb, var(--needs) 55%, transparent);
  }

  .checks {
    list-style: none;
    margin: 1.8em 0 0;
    padding: 0;
    width: 100%;
  }
  li {
    display: flex;
    gap: 1ch;
    white-space: nowrap;
  }
  .mark {
    flex: none;
  }
  .label {
    flex: none;
    color: var(--text);
  }
  .dots {
    flex: 1 1 0;
    min-width: 0;
    overflow: hidden;
    color: var(--line-strong);
  }
  .detail {
    flex: none;
    color: var(--text-dim);
  }
  .ok .mark {
    color: var(--live);
  }
  .pending .mark,
  .pending .detail {
    color: var(--needs);
  }
  .fail .mark,
  .fail .detail {
    color: var(--down);
  }
  .skipped .mark,
  .skipped .detail {
    color: var(--text-faint);
  }

  .bar {
    position: relative;
    width: 100%;
    margin-top: 1.2em;
    height: 1.25em;
    overflow: hidden;
    white-space: nowrap;
  }
  .empty,
  .full {
    position: absolute;
    left: 0;
    top: 0;
    overflow: hidden;
  }
  .empty {
    width: 100%;
    color: var(--line-strong);
  }
  .full {
    width: 0;
    color: var(--live);
  }
  .bar[data-p='20'] .full {
    width: 20%;
  }
  .bar[data-p='40'] .full {
    width: 40%;
  }
  .bar[data-p='60'] .full {
    width: 60%;
  }
  .bar[data-p='80'] .full {
    width: 80%;
  }
  .bar[data-p='100'] .full {
    width: 100%;
  }

  .foot {
    position: absolute;
    bottom: calc(var(--safe-b) + var(--sp-3));
    margin: 0;
    color: var(--text-faint);
    font-size: 0.85em;
    text-align: center;
  }

  /* the glow is decoration: it stops when the person asks for less motion
     (the saved setting, or the device's own preference) */
  :global(html[data-motion='reduced']) .art,
  :global(html[data-motion='reduced']) .tag {
    text-shadow: none;
  }
  :global(html[data-motion='reduced']) .rule span {
    box-shadow: none;
  }
  @media (prefers-reduced-motion: reduce) {
    .art,
    .tag {
      text-shadow: none;
    }
    .rule span {
      box-shadow: none;
    }
  }
</style>
