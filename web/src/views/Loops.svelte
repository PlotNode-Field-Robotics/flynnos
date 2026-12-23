<script lang="ts">
  // Checkpoints and open loops per project (F-057.2). Read only: a loop is
  // closed or handed back in chat, never from here. Every word and number
  // comes from GET /api/v1/loops. When the server cannot be read the screen
  // says so and keeps the last answer marked out of date, with when it was
  // read; it never shows a count or an age it does not have (RL-16). Text is
  // always text (no HTML is ever built from a record).
  import Linked from '../lib/Linked.svelte';
  import { onMount } from 'svelte';
  import { ago } from '../lib/greeting';
  import { ageWords, getLoops, owesWords, type LoopCheckpoint, type LoopList, type LoopsResponse } from '../lib/loops';
  import { status } from '../lib/status.svelte';

  let data = $state<LoopsResponse | null>(null);
  /** When this device last got an answer (its own clock; only for "read N ago"). */
  let readAt = $state<number | null>(null);
  let failed = $state(false);
  let now = $state(Date.now());
  let loading = $state(true);

  // the newest answer wins: an older, slower one never overwrites it
  let seq = 0;

  async function load() {
    const mine = ++seq;
    loading = true;
    try {
      const r = await getLoops();
      if (mine !== seq) return;
      data = r;
      readAt = Date.now();
      failed = false;
    } catch {
      // a 401 already sent the person to sign-in (api.ts); anything else is shown
      if (mine === seq) failed = true;
    } finally {
      if (mine === seq) loading = false;
    }
  }

  onMount(() => {
    void load();
    const tick = setInterval(() => {
      now = Date.now();
      if (document.visibilityState === 'visible') void load();
    }, 60_000);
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

  const readAgo = $derived(readAt === null ? '' : ago((now - readAt) / 1000));

  const LISTS = [
    ['done', 'Done'],
    ['decided', 'Decided'],
    ['next', 'Next'],
    ['blocked', 'Blocked'],
  ] as const;

  const named = (p: { id: string; name: string | null }) => p.name ?? p.id;
  const checkpointAge = (c: LoopCheckpoint, d: LoopsResponse) => `${ageWords(d.now_ms - c.at_ms)} ago`;
  const more = (l: LoopList) => l.total - l.rows.length;
</script>

{#snippet checkpoint(c: LoopCheckpoint | null, d: LoopsResponse)}
  {#if c === null}
    <p class="quiet" data-testid="no-checkpoint">No checkpoint has been written yet.</p>
  {:else}
    <div class="cp" data-testid="checkpoint">
      <p class="summary">{c.summary ?? 'No summary shown.'}</p>
      {#each LISTS as [key, label] (key)}
        {#if c[key].length > 0}
          <h4 class:blocked={key === 'blocked'}>{label}</h4>
          <ul class="lines" data-list={key}>
            {#each c[key] as line, i (i)}
              <li>{line}</li>
            {/each}
          </ul>
        {/if}
      {/each}
      <p class="hint">
        <a class="mono" href={`/i/${c.id}`}>{c.id}</a>
        by {c.by}, {checkpointAge(c, d)}{c.count > 1 ? `, ${c.count} checkpoints in all` : ''}
      </p>
    </div>
  {/if}
{/snippet}

{#snippet loopRows(l: LoopList)}
  {#if l.total === 0}
    <p class="quiet" data-testid="no-loops">No open loops.</p>
  {:else}
    <ul class="loops" data-testid="loops">
      {#each l.rows as r (r.id)}
        <li data-loop={r.id}>
          <!-- the loop's link lies over the card; links inside its text lie over that (FT-1677) -->
          <div class="card">
            <a class="row" href={`/i/${r.id}`} aria-label={`Open ${r.id}`}></a>
            <span class="text"><span class="mono">{r.id}</span> <Linked text={r.text ?? 'No text shown.'} /></span>
            <span class="meta">
              <span class="age">Open {ageWords(r.age_ms)}</span>
              <span>{owesWords(r.owes)}</span>
            </span>
          </div>
          {#if r.item}
            <a class="about" href={`/i/${r.item}`}>About <span class="mono">{r.item}</span></a>
          {/if}
        </li>
      {/each}
    </ul>
    {#if more(l) > 0}
      <p class="hint">And {more(l)} more, newer than these.</p>
    {/if}
  {/if}
{/snippet}

<div class="page">
  <h1>Checkpoints and open loops</h1>
  <p class="intro">Where each project stands, and what is still owed. Read only: loops are closed or handed back in chat.</p>

  {#if failed}
    <div class="stale" role="alert" data-testid="stale" data-state={data ? 'stale' : 'error'}>
      {#if data}
        <p>
          Cannot read the latest. This is out of date: last read {readAgo}.
        </p>
      {:else}
        <p>Cannot load checkpoints and loops. Nothing is shown because nothing has been read.</p>
      {/if}
      <button class="btn" type="button" onclick={() => void load()} disabled={loading}>Try again</button>
    </div>
  {/if}

  {#if !data}
    {#if !failed}<p class="hint" role="status">Loading</p>{/if}
  {:else}
    <div class="body" data-testid="loops-body" data-state={failed ? 'stale' : 'fresh'}>
      {#if !failed}
        <p class="hint" data-testid="read">
          {data.loops_total} open loop{data.loops_total === 1 ? '' : 's'}. Read {readAgo}.
        </p>
      {/if}

      {#each data.projects as p (p.id)}
        <section class="proj" aria-labelledby={`h-${p.id}`} data-project={p.id}>
          <h2 id={`h-${p.id}`}>
            <a href={`/i/${p.id}`}>{named(p)}</a>
            {#if p.status}<span class="chip">{p.status}</span>{/if}
          </h2>
          <h3>Latest checkpoint</h3>
          {@render checkpoint(p.checkpoint, data)}
          <h3>Open loops, oldest first</h3>
          {@render loopRows(p.loops)}
        </section>
      {/each}
      {#if data.projects_total > data.projects.length}
        <p class="hint">And {data.projects_total - data.projects.length} more projects not shown.</p>
      {/if}
      {#if data.projects.length === 0}
        <p class="quiet" data-testid="no-projects">There are no projects yet.</p>
      {/if}

      <section class="proj" aria-labelledby="h-none" data-project="none">
        <h2 id="h-none">No project</h2>
        <h3>Latest checkpoint</h3>
        {@render checkpoint(data.no_project.checkpoint, data)}
        <h3>Open loops, oldest first</h3>
        {@render loopRows(data.no_project.loops)}
      </section>
    </div>
  {/if}
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    max-width: 90ch;
  }

  .body {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
  }

  .body[data-state='stale'] {
    opacity: 0.7;
  }

  .intro,
  .hint,
  .quiet {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .stale {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-3) var(--sp-4);
    border-radius: var(--radius);
    border: 1px solid var(--needs);
    background: var(--ink-2);
    color: var(--needs);
  }

  .proj {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-4);
    border-radius: var(--radius);
    background: var(--ink-2);
    border: 1px solid var(--line);
  }

  h2 {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  h2 a {
    display: inline-flex;
    align-items: center;
    min-height: 44px;
    color: inherit;
  }

  h3 {
    margin-top: var(--sp-2);
    font-size: var(--fs-m);
    font-weight: 600;
  }

  h4 {
    margin-top: var(--sp-2);
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  h4.blocked {
    color: var(--needs);
  }

  .chip {
    font-size: var(--fs-s);
    font-weight: 400;
    color: var(--text-dim);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    padding: 0 var(--sp-2);
  }

  .summary {
    font-weight: 600;
    overflow-wrap: anywhere;
  }

  .lines,
  .loops {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
  }

  .lines li {
    overflow-wrap: anywhere;
  }

  .loops li {
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
    background: var(--ink-3);
  }

  .card {
    position: relative;
  }

  .row {
    position: absolute;
    inset: 0;
  }

  .text :global(a) {
    position: relative;
    z-index: 1;
  }

  .card,
  .about {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-height: 44px;
    padding: var(--sp-2) var(--sp-3);
    color: inherit;
    justify-content: center;
  }

  .about {
    border-top: 1px solid var(--line);
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .text {
    overflow-wrap: anywhere;
  }

  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-3);
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .hint a {
    display: inline-flex;
    align-items: center;
    min-height: 44px;
  }

  .mono {
    font-family: var(--font-mono);
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }
</style>
