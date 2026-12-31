<script lang="ts">
  // Now answers "what is happening, and what is stuck" at a glance: what waits
  // on you first, then one row per session with what it is waiting for. Every
  // row is the server's answer (/api/v1/now); red is the server's word. When a
  // refresh fails the last answer stays on screen, marked stale with its real
  // age (RL-16). It only reads. Text only: nothing is rendered as markup.
  import { onMount, type Component } from 'svelte';
  import { ago } from '../lib/greeting';
  import { light } from '../lib/light.svelte';
  import { getNow, tickets, waitWords, type NowResponse, type NowRow } from '../lib/now';
  import { proposalWords, RULES_HASH } from '../lib/proposal';
  import { hrefFor } from '../lib/router.svelte';
  import { showRules } from '../lib/showRules.svelte';
  import { status } from '../lib/status.svelte';

  // lane 6B mount: "Said today" under the board. Asked for by pattern, so the
  // screen builds and works while lib/SaidToday.svelte is not there.
  const SaidToday = Object.values(
    import.meta.glob<Component>('../lib/SaidToday.svelte', { eager: true, import: 'default' }),
  )[0];

  let board = $state<NowResponse | null>(null);
  let failed = $state(false);
  let now = $state(Date.now());

  // the newest answer wins: an older, slower one never overwrites it
  let seq = 0;

  async function load() {
    const mine = ++seq;
    try {
      const b = await getNow();
      if (mine !== seq) return;
      board = b;
      failed = false;
    } catch {
      // a 401 already sent the person to sign-in (api.ts); anything else is shown
      if (mine === seq) failed = true;
    }
  }

  onMount(() => {
    void load();
    const tick = setInterval(() => {
      now = Date.now();
      if (document.visibilityState === 'visible') void load();
    }, 30_000);
    const onVisible = () => {
      if (document.visibilityState !== 'visible') return;
      now = Date.now();
      void load();
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      clearInterval(tick);
      document.removeEventListener('visibilitychange', onVisible);
    };
  });

  // a change notice on the stream: look again shortly (one look for a burst)
  $effect(() => {
    const s = status.lastSeq;
    if (s === null) return;
    const t = setTimeout(() => void load(), 800);
    return () => clearTimeout(t);
  });

  // the rules and procedures that wait for his yes are one more row
  const proposals = $derived(light.digest?.proposals);
  const onYou = $derived((board?.waiting_on_you.count ?? 0) + (proposals ? 1 : 0));

  const age = (ms: number) => ago((now - ms) / 1000);
  const href = (id: string) => `/i/${encodeURIComponent(id)}`;

  // stuck rows first; otherwise the server's order
  const rows = $derived(board ? [...board.rows].sort((a, b) => Number(!!b.red) - Number(!!a.red)) : []);
  const stuck = $derived(rows.filter((r) => r.red).length);

  // nothing is said of a session that told us neither
  const who = (r: NowRow) => [r.role, r.model].filter(Boolean).join(' · ');

  function meta(r: NowRow): string {
    const bits = who(r) ? [who(r)] : [];
    // on a stuck row that waits on nothing, the line above says what is known
    if (r.state && !(r.red && !r.wait)) bits.push(r.state);
    if (r.last_write_ms) bits.push(`last change ${age(r.last_write_ms)}`);
    if (r.holds?.length) bits.push(`holds ${r.holds.join(', ')}`);
    if (r.session) bits.push(r.session);
    return bits.join(' · ');
  }
</script>

{#snippet card(r: NowRow)}
  <span class="line">
    {#if r.item}<span class="mono">{r.item}</span> {r.title}{:else}No ticket{/if}
  </span>
  <span class="wait">{waitWords(r, now)}{r.wait?.since_ms ? `, since ${age(r.wait.since_ms)}` : ''}</span>
  {#if r.wait?.then}<span class="meta">Then: {r.wait.then}</span>{/if}
  {#if meta(r)}<span class="meta">{meta(r)}</span>{/if}
{/snippet}

<div class="page">
  <h1>Now</h1>

  {#if !board}
    {#if failed}
      <p class="problem" role="alert">Cannot load what is happening now. Check the connection; this page tries again by itself.</p>
    {:else}
      <p class="hint" role="status">Loading</p>
    {/if}
  {:else}
    <p class="hint" data-testid="asof" data-stale={failed ? 'true' : 'false'}>
      Read from the server {age(board.at_ms)}.
      {#if failed}<strong class="stale">Stale: cannot refresh. This is the last answer.</strong>{/if}
    </p>

    <section aria-labelledby="n-you" class="block">
      <h2 id="n-you">Waiting on you: {onYou}</h2>
      {#if onYou === 0}
        <p class="quiet">Nothing is waiting on you.</p>
      {:else}
        {#if board.waiting_on_you.frees > 0}
          <p class="hint">Your answers free {tickets(board.waiting_on_you.frees)}.</p>
        {/if}
        <ul class="rows">
          {#if proposals}
            <li data-ask="proposals">
              <a class="row" href={hrefFor('home') + RULES_HASH} onclick={showRules}><span class="line">{proposalWords(proposals)}</span></a>
            </li>
          {/if}
          {#each board.waiting_on_you.rows as a, i (i)}
            <li data-ask={a.item}>
              <a class="row" href={href(a.item)}>
                <span class="line"><span class="mono">{a.item}</span> {a.title}</span>
                {#if a.frees}<span class="meta">Frees {tickets(a.frees)}</span>{/if}
              </a>
            </li>
          {/each}
        </ul>
      {/if}
    </section>

    <section aria-labelledby="n-work" class="block">
      <h2 id="n-work">Working</h2>
      {#if rows.length === 0}
        <p class="quiet">Nobody is working right now.</p>
      {:else}
        {#if stuck > 0}
          <p class="problem">{stuck} stuck</p>
        {/if}
        <ul class="rows">
          {#each rows as r, i (i)}
            <li data-row={r.item ?? ''} data-red={r.red ? 'true' : 'false'}>
              {#if r.item}
                <a class="row" class:red={r.red} href={href(r.item)}>{@render card(r)}</a>
              {:else}
                <div class="row" class:red={r.red}>{@render card(r)}</div>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  {/if}

  {#if SaidToday}<SaidToday />{/if}
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    max-width: 90ch;
  }

  .block {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .hint,
  .quiet {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .problem,
  .stale {
    color: var(--needs);
    font-size: var(--fs-s);
  }

  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .row {
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 2px;
    min-height: 44px;
    padding: var(--sp-2) var(--sp-3);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    border: 1px solid var(--line);
    color: inherit;
    text-decoration: none;
  }

  a.row:hover {
    background: var(--ink-3);
  }

  .red {
    border-color: var(--needs);
    border-left-width: 4px;
  }

  .red .wait {
    color: var(--needs);
    font-weight: 600;
  }

  .line,
  .wait,
  .meta {
    overflow-wrap: anywhere;
  }

  .meta {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .mono {
    font-family: var(--font-mono);
    font-size: var(--fs-s);
  }
</style>
