<script lang="ts">
  // Work answers "where are we" without Claude open: who is working on what,
  // what waits on Flynn, what is blocked and by what, what is next, and what is
  // due. One index over the ledger, not a copy of it: every row is the server's
  // answer (/api/v1/work) and links to its item page. Titles, ages and counts
  // are only what the server sent; a group with nothing in it says so (RL-16).
  // When a refresh fails the last answer stays on screen, marked stale with
  // its real age. Text only: nothing here is rendered as markup.
  import { onMount } from 'svelte';
  import { ago } from '../lib/greeting';
  import { light } from '../lib/light.svelte';
  import { proposalWords, RULES_HASH } from '../lib/proposal';
  import { hrefFor } from '../lib/router.svelte';
  import { showRules } from '../lib/showRules.svelte';
  import { status } from '../lib/status.svelte';
  import type { WorkGroup, WorkResponse, WorkRow } from '../lib/types';
  import { getWork } from '../lib/work';

  let work = $state<WorkResponse | null>(null);
  let failed = $state(false);
  let now = $state(Date.now());

  const when = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

  // the newest answer wins: an older, slower one never overwrites it
  let seq = 0;

  async function load() {
    const mine = ++seq;
    try {
      const w = await getWork();
      if (mine !== seq) return;
      work = w;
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

  const age = (ms: number) => ago((now - ms) / 1000);
  const href = (id: string) => `/i/${encodeURIComponent(id)}`;

  const asOf = $derived(work ? `Read from the server ${age(work.at_ms)}, ${when.format(new Date(work.at_ms))}.` : '');

  // as of the server's read: its own clock for both numbers, not this device's
  function left(expiresMs: number, atMs: number): string {
    const s = (expiresMs - atMs) / 1000;
    if (s <= 0) return 'The hold had run out when this was read';
    const m = Math.round(s / 60);
    return m < 1 ? 'Holds for under a minute more' : `Holds for ${m} more minute${m === 1 ? '' : 's'} (as read)`;
  }

  function meta(r: WorkRow): string {
    const bits: string[] = [];
    if (r.project) bits.push(r.project.name);
    if (r.due) bits.push(`due ${r.due}`);
    if (r.status) bits.push(r.status);
    bits.push(`changed ${age(r.updated_ms)}`);
    return bits.join(' · ');
  }

  const more = (g: WorkGroup) => g.total - g.rows.length;
  const percent = (p: number | null) => (p === null ? null : `${Math.round(p * 100)}%`);

  const COUNT_WORDS: [string, string][] = [
    ['working', 'working'],
    ['waiting_on_flynn', 'waiting on Flynn'],
    ['blocked', 'blocked'],
    ['next', 'next'],
    ['overdue', 'overdue'],
    ['due_soon', 'due soon'],
  ];
</script>

{#snippet row(r: WorkRow, id: string)}
  <li data-row={id}>
    <a class="row" href={href(r.id)}>
      <span class="line"><span class="mono">{r.id}</span> {r.title}</span>
      <span class="meta">{meta(r)}</span>
    </a>
  </li>
{/snippet}

{#snippet group(g: WorkGroup, id: string, none: string)}
  {#if g.total === 0}
    <p class="quiet">{none}</p>
  {:else}
    <ul class="rows" data-group={id}>
      {#each g.rows as r (r.id)}
        {@render row(r, id)}
      {/each}
    </ul>
    {#if more(g) > 0}
      <p class="hint">And {more(g)} more.</p>
    {/if}
  {/if}
{/snippet}

<div class="page">
  <h1>Work</h1>

  {#if !work}
    {#if failed}
      <p class="problem" role="alert">Cannot load the work overview. Check the connection; this page tries again by itself.</p>
    {:else}
      <p class="hint" role="status">Loading</p>
    {/if}
  {:else}
    <p class="hint" data-testid="asof" data-stale={failed ? 'true' : 'false'}>
      {asOf}
      {#if failed}<strong class="stale">Stale: cannot refresh. This is the last answer.</strong>{/if}
    </p>

    <section aria-labelledby="w-working" class="block" data-stale={failed ? 'true' : 'false'}>
      <h2 id="w-working">Working now</h2>
      {#if work.working.length === 0}
        <p class="quiet">Nobody is holding any work right now.</p>
      {:else}
        {#each work.working as c (c.claim)}
          <div class="claim" data-claim={c.claim}>
            <p class="who">
              <strong>{c.agent}</strong>
              <span class="hint">session {c.session} · {left(c.expires_ms, work.at_ms)}</span>
            </p>
            <ul class="rows">
              {#each c.items as r (r.id)}
                {@render row(r, 'working')}
              {/each}
            </ul>
          </div>
        {/each}
      {/if}
    </section>

    <section aria-labelledby="w-needs" class="block" data-stale={failed ? 'true' : 'false'}>
      <h2 id="w-needs">Waiting on Flynn</h2>
      {#if light.digest?.proposals}
        <ul class="rows">
          <li>
            <a class="row" href={hrefFor('home') + RULES_HASH} onclick={showRules}><span class="line">{proposalWords(light.digest.proposals)}</span></a>
          </li>
        </ul>
      {/if}
      {#if !light.digest?.proposals || work.waiting_on_flynn.total > 0}
        {@render group(work.waiting_on_flynn, 'waiting_on_flynn', 'Nothing is waiting on you.')}
      {/if}
    </section>

    <section aria-labelledby="w-blocked" class="block" data-stale={failed ? 'true' : 'false'}>
      <h2 id="w-blocked">Blocked</h2>
      {#if work.blocked.total === 0}
        <p class="quiet">Nothing is blocked.</p>
      {:else}
        <ul class="rows" data-group="blocked">
          {#each work.blocked.rows as r (r.id)}
            <li data-row="blocked">
              <a class="row" href={href(r.id)}>
                <span class="line"><span class="mono">{r.id}</span> {r.title}</span>
                <span class="meta">{meta(r)}</span>
              </a>
              <ul class="by">
                {#each r.blocked_by ?? [] as b (b.id)}
                  <li>
                    <a class="row" href={href(b.id)}>
                      <span class="line">Waiting on <span class="mono">{b.id}</span> {b.title}</span>
                    </a>
                  </li>
                {/each}
                {#if (r.other_blockers ?? 0) > 0}
                  <li class="hint note">And {r.other_blockers} more blocker{r.other_blockers === 1 ? '' : 's'} not shown here.</li>
                {/if}
              </ul>
            </li>
          {/each}
        </ul>
        {#if more(work.blocked) > 0}
          <p class="hint">And {more(work.blocked)} more.</p>
        {/if}
      {/if}
    </section>

    <section aria-labelledby="w-next" class="block" data-stale={failed ? 'true' : 'false'}>
      <h2 id="w-next">Next up</h2>
      {@render group(work.next, 'next', 'Nothing is ready to start.')}
    </section>

    <section aria-labelledby="w-overdue" class="block" data-stale={failed ? 'true' : 'false'}>
      <h2 id="w-overdue">Overdue</h2>
      {@render group(work.overdue, 'overdue', 'Nothing is overdue.')}
    </section>

    <section aria-labelledby="w-soon" class="block" data-stale={failed ? 'true' : 'false'}>
      <h2 id="w-soon">Due soon</h2>
      {@render group(work.due_soon, 'due_soon', 'Nothing is due soon.')}
    </section>

    <section aria-labelledby="w-projects" class="block" data-stale={failed ? 'true' : 'false'}>
      <h2 id="w-projects">Projects</h2>
      {#if work.projects.length === 0}
        <p class="quiet">No open projects.</p>
      {:else}
        <ul class="cards">
          {#each work.projects as p (p.id)}
            <li class="card" data-project={p.id}>
              <span class="label"><span class="mono">{p.id}</span> {p.name}</span>
              {#if p.status}<span class="fact">{p.status}</span>{/if}
              {#if percent(p.progress) !== null}<span class="fact">{percent(p.progress)} of its steps done</span>{/if}
              {#each COUNT_WORDS as [k, word] (k)}
                {#if (p.counts[k] ?? 0) > 0}<span class="fact">{p.counts[k]} {word}</span>{/if}
              {/each}
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  {/if}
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

  .rows,
  .by {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
  }

  .by {
    padding-left: var(--sp-4);
  }

  .note {
    min-height: 0;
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

  .row:hover {
    background: var(--ink-3);
  }

  .line {
    overflow-wrap: anywhere;
  }

  .meta {
    color: var(--text-dim);
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }

  .claim {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-3) var(--sp-4);
    border-radius: var(--radius);
    background: var(--ink-2);
    border: 1px solid var(--line);
  }

  .who {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
    align-items: baseline;
  }

  .cards {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
    gap: var(--sp-3);
  }

  .card {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    padding: var(--sp-4);
    border-radius: var(--radius);
    background: var(--ink-2);
    border: 1px solid var(--line);
  }

  .label {
    font-weight: 600;
    overflow-wrap: anywhere;
  }

  .fact {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .mono {
    font-family: var(--font-mono);
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }
</style>
