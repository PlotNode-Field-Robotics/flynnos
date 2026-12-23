<script lang="ts">
  // The decision register (F-057.3), read only. Decisions are made in chat;
  // this screen only shows them. Three rules shape it (RL-18, RL-19, RL-20):
  //  * Flynn's exact words and Claude's reading are two separate blocks, each
  //    with its own heading and label, and the words are shown exactly as
  //    stored (line breaks and spacing kept, nothing cut or tidied);
  //  * a suggestion is never shown as a decision: the status is written out;
  //  * a superseded decision stays in the list, greyed, with a link to what
  //    replaced it.
  // All text is shown as text. Nothing here is rendered as HTML.
  import { onMount } from 'svelte';
  import Linked from '../lib/Linked.svelte';
  import { hrefFor, itemHref, linkClick, navigate, openItem, route } from '../lib/router.svelte';
  import {
    STATUS_FILTERS,
    getDecision,
    getDecisions,
    linkWords,
    statusWords,
    wordsLabel,
    type Decision,
    type DecisionList,
    type DecisionRef,
  } from '../lib/decisions';

  let query = $state('');
  let status = $state('');
  let list = $state<DecisionList | null>(null);
  let listFailed = $state(false);
  let one = $state<Decision | null>(null);
  let oneState = $state<'loading' | 'ok' | 'missing' | 'failed'>('loading');

  const when = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

  /** An id of a decision stays in the register; anything else opens its own page. */
  const isDecisionId = (id: string) => /^[FD]-\d+$/.test(id);

  // the list: asked again a moment after the last keystroke; the newest answer
  // wins, and a request that is no longer wanted is cancelled
  $effect(() => {
    if (route.id) return;
    const q = query;
    const s = status;
    const ctl = new AbortController();
    const t = setTimeout(
      async () => {
        try {
          const l = await getDecisions(q, s, ctl.signal);
          list = l;
          listFailed = false;
        } catch {
          // a 401 already sent the person to sign-in (api.ts); a cancel is not a failure
          if (!ctl.signal.aborted) listFailed = true;
        }
      },
      q ? 250 : 0,
    );
    return () => {
      clearTimeout(t);
      ctl.abort();
    };
  });

  // one decision
  $effect(() => {
    const id = route.id;
    if (!id) return;
    one = null;
    oneState = 'loading';
    const ctl = new AbortController();
    void getDecision(id, ctl.signal).then(
      (d) => {
        one = d;
        oneState = 'ok';
      },
      (e: unknown) => {
        if (ctl.signal.aborted) return;
        oneState = e instanceof Error && e.message.startsWith('404') ? 'missing' : 'failed';
      },
    );
    return () => ctl.abort();
  });

  let heading: HTMLHeadingElement | undefined = $state();
  onMount(() => heading?.focus());

  function open(e: MouseEvent, id: string) {
    linkClick(e, 'decisions', null, id);
  }

  const emptyWhy = $derived(
    query.trim() || status
      ? 'Nothing matches. Try other words or another status.'
      : 'No decisions are recorded yet. They appear here once they are written down.',
  );
</script>

{#snippet ref(r: DecisionRef)}
  <a class="chip" href={hrefFor('decisions', null, r.id)} onclick={(e) => open(e, r.id)}>
    {r.id}{r.title ? ` ${r.title}` : ''}
  </a>
{/snippet}

{#if !route.id}
  <div class="page">
    <h1 bind:this={heading} tabindex="-1">Decisions</h1>
    <p class="dim">
      What Flynn decided. Read only: decisions are made in chat. His words and Claude's reading are kept apart.
    </p>
    <form class="filters" role="search" onsubmit={(e) => e.preventDefault()}>
      <label class="field grow">
        <span>Search decisions</span>
        <input type="search" bind:value={query} maxlength="100" autocomplete="off" placeholder="A word, a number, a title" />
      </label>
      <label class="field">
        <span>Status</span>
        <select bind:value={status}>
          {#each STATUS_FILTERS as f (f.value)}
            <option value={f.value}>{f.label}</option>
          {/each}
        </select>
      </label>
    </form>

    {#if listFailed}
      <p class="problem" role="alert">The decisions could not be loaded. Check the connection and try again.</p>
    {:else if list === null}
      <p class="dim" role="status">Loading decisions.</p>
    {:else if list.rows.length === 0}
      <section class="empty"><p>{emptyWhy}</p></section>
    {:else}
      <p class="dim" role="status" data-testid="count">
        {list.total} {list.total === 1 ? 'decision' : 'decisions'}{list.truncated ? ', the newest are shown' : ''}
      </p>
      <ul class="rows">
        {#each list.rows as r (r.id)}
          <li class="row" class:grey={r.superseded} data-superseded={r.superseded}>
            <a class="open" href={hrefFor('decisions', null, r.id)} onclick={(e) => open(e, r.id)}>
              <span class="top">
                <span class="id">{r.id}</span>
                <span class="status" class:suggest={r.status === 'proposed' || r.status === 'discussing'}>
                  {statusWords(r.status)}
                </span>
                {#if r.superseded}<span class="status sup">Superseded</span>{/if}
                {#if r.date}<span class="date">{r.date}</span>{/if}
              </span>
              <span class="title">{r.title ?? 'Untitled'}</span>
            </a>
            {#if r.superseded_by.length > 0}
              <p class="by">
                Replaced by
                {#each r.superseded_by as s (s.id)}{@render ref(s)}{/each}
              </p>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  </div>
{:else}
  <article class="page detail">
    <a class="back" href={hrefFor('decisions')} onclick={(e) => linkClick(e, 'decisions')}>All decisions</a>
    {#if oneState === 'loading'}
      <p class="dim" role="status">Loading.</p>
    {:else if oneState === 'missing'}
      <h1 bind:this={heading} tabindex="-1">Not found</h1>
      <p class="dim">There is no decision {route.id}.</p>
    {:else if oneState === 'failed' || !one}
      <p class="problem" role="alert">This decision could not be loaded.</p>
    {:else}
      <header>
        <p class="top">
          <span class="id">{one.id}</span>
          <span class="status" class:suggest={one.status === 'proposed' || one.status === 'discussing'}>
            {statusWords(one.status)}
          </span>
          {#if one.date}<span class="date">{one.date}</span>{/if}
        </p>
        <h1 bind:this={heading} tabindex="-1">{one.title ?? 'Untitled'}</h1>
      </header>

      {#if one.superseded}
        <section class="note sup" data-testid="superseded">
          <h2>Superseded</h2>
          <p>This decision has been replaced. Later decisions win; this one stays on record.</p>
          <p>
            Replaced by
            {#each one.superseded_by as s (s.id)}{@render ref(s)}{/each}
          </p>
        </section>
      {/if}

      {#if one.question}
        <section>
          <h2>The question</h2>
          <p class="text"><Linked text={one.question} /></p>
        </section>
      {/if}

      {#if one.kind === 'decision'}
        <section class="words" class:unconfirmed={one.words !== null && !one.words.confirmed} data-testid="words" aria-labelledby="w-h">
          <!-- "Flynn's exact words" only when the label says he stands behind them (RL-18) -->
          <h2 id="w-h">{one.words && !one.words.confirmed ? 'Words as relayed (not confirmed by Flynn)' : "Flynn's exact words"}</h2>
          {#if one.words}
            <p class="label" class:warn={!one.words.confirmed} role={one.words.confirmed ? undefined : 'note'}>{wordsLabel(one.words)}</p>
            <blockquote class="verbatim"><Linked text={one.words.text} /></blockquote>
          {:else}
            <p class="dim">No exact words are recorded for this decision.</p>
          {/if}
        </section>

        <section class="reading" data-testid="reading" aria-labelledby="r-h">
          <h2 id="r-h">Claude's reading</h2>
          <p class="label">Claude's interpretation of the words above. It is not Flynn's own wording.</p>
          {#if one.reading}
            <p class="text"><Linked text={one.reading} /></p>
          {:else}
            <p class="dim">No reading is recorded.</p>
          {/if}
        </section>
      {:else}
        <section class="words" data-testid="recorded" aria-labelledby="t-h">
          <h2 id="t-h">Recorded text</h2>
          <p class="label">Copied as written when it was recorded. It is kept as it was and never edited.</p>
          {#if one.heading}<p class="dim">{one.heading}</p>{/if}
          {#if one.recorded_text}
            <blockquote class="verbatim"><Linked text={one.recorded_text} /></blockquote>
          {:else}
            <p class="dim">No text is recorded.</p>
          {/if}
        </section>
      {/if}

      {#if one.options.length > 0}
        <section>
          <h2>Options</h2>
          <ul class="plain">
            {#each one.options as o, i (i)}<li><Linked text={o} /></li>{/each}
          </ul>
        </section>
      {/if}

      {#if one.outcome}
        <section>
          <h2>Outcome</h2>
          <p class="text"><Linked text={one.outcome} /></p>
        </section>
      {/if}

      {#if one.body}
        <section>
          <h2>As written</h2>
          <p class="text"><Linked text={one.body} /></p>
        </section>
      {/if}

      {#if one.addenda.length > 0}
        <section>
          <h2>Added later</h2>
          <ul class="plain">
            {#each one.addenda as a, i (i)}
              <li>
                <strong>{a.title ?? 'Note'}</strong>{a.at ? `, ${a.at}` : ''}
                {#if a.body}<span class="text"><Linked text={a.body} /></span>{/if}
              </li>
            {/each}
          </ul>
        </section>
      {/if}

      {#if one.supersedes.length > 0 || one.superseded_by.length > 0 || one.amends.length > 0}
        <section>
          <h2>Supersedes and amends</h2>
          {#if one.supersedes.length > 0}
            <p>
              Supersedes
              {#each one.supersedes as s (s.id)}{@render ref(s)}{/each}
            </p>
          {/if}
          {#if one.superseded_by.length > 0}
            <p>
              Superseded by
              {#each one.superseded_by as s (s.id)}{@render ref(s)}{/each}
            </p>
          {/if}
          {#if one.amends.length > 0}
            <p class="dim">Amends: {one.amends.join(', ')}</p>
          {/if}
        </section>
      {/if}

      {#if one.links.length > 0}
        <section>
          <h2>Links</h2>
          <ul class="plain">
            {#each one.links as l, i (i)}
              <li>
                <span class="dim">{linkWords(l)}</span>
                {#if l.id}
                  {#if isDecisionId(l.id)}
                    <a class="chip" href={hrefFor('decisions', null, l.id)} onclick={(e) => open(e, l.id ?? '')}>
                      {l.id}{l.title ? ` ${l.title}` : ''}
                    </a>
                  {:else if /^[A-Z]{1,3}-\d{1,12}$/.test(l.id)}
                    <!-- any other item opens on its own page -->
                    <a class="chip" href={itemHref(l.id)} onclick={(e) => openItem(e, l.id ?? '')}>
                      {l.id}{l.title ? ` ${l.title}` : ''}
                    </a>
                  {:else}
                    <span class="chip plainchip">{l.id}{l.title ? ` ${l.title}` : ''}</span>
                  {/if}
                {:else if l.ref}
                  <span class="chip plainchip">{l.ref}</span>
                {/if}
              </li>
            {/each}
          </ul>
        </section>
      {/if}

      <footer class="dim">
        {#if one.source}<p>Source: {one.source}</p>{/if}
        <p>Recorded by {one.recorded_by}, {when.format(new Date(one.recorded_at))}.</p>
      </footer>
    {/if}
    <button class="btn btn-quiet" type="button" onclick={() => navigate('decisions')}>Back to the list</button>
  </article>
{/if}

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    max-width: 78ch;
  }

  h1:focus {
    outline: none;
  }

  .dim {
    color: var(--text-dim);
  }

  .filters {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-3);
    align-items: flex-end;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  .grow {
    flex: 1 1 220px;
  }

  input,
  select {
    min-height: 44px;
    font-size: 16px;
    padding: 0 var(--sp-3);
    color: var(--text);
    background: var(--ink-2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
  }

  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
    overflow: hidden;
  }

  .row + .row {
    border-top: 1px solid var(--line);
  }

  /* a superseded decision stays in the list, quieter */
  .row.grey {
    opacity: 0.65;
  }

  .open {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    min-height: 56px;
    padding: var(--sp-3) var(--sp-4);
    color: var(--text);
  }

  .open:hover {
    background: var(--ink-3);
  }

  .top {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
    align-items: center;
    margin: 0;
    font-size: var(--fs-s);
  }

  .id {
    font-family: var(--font-mono);
    color: var(--text-dim);
  }

  .status {
    padding: 2px var(--sp-2);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
  }

  .status.suggest {
    border-color: var(--needs);
    color: var(--needs);
  }

  .status.sup {
    border-style: dashed;
  }

  .date {
    color: var(--text-dim);
  }

  .by {
    margin: 0;
    padding: 0 var(--sp-4) var(--sp-3);
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .chip {
    display: inline-flex;
    align-items: center;
    min-height: 44px;
    margin-inline-start: var(--sp-2);
    padding: 0 var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    color: var(--live);
  }

  .plainchip {
    color: var(--text-dim);
  }

  .back {
    display: inline-flex;
    align-items: center;
    align-self: flex-start;
    min-height: 44px;
    color: var(--live);
  }

  .detail section {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .detail h2 {
    font-size: var(--fs-l);
  }

  .text {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  /* his words: kept exactly, in their own block */
  .words {
    padding: var(--sp-4);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
    background: var(--ink-2);
  }

  .verbatim {
    margin: 0;
    padding: var(--sp-2) var(--sp-3);
    border-inline-start: 3px solid var(--text-dim);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  /* Claude's reading: a different block, dashed and set back */
  .reading {
    padding: var(--sp-4);
    border: 1px dashed var(--line-strong);
    border-radius: var(--radius);
    background: var(--ink-3);
  }

  .label {
    margin: 0;
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  .label.warn {
    color: var(--needs);
    font-size: var(--fs-m);
    font-weight: 650;
  }

  .words.unconfirmed {
    border: 2px solid var(--needs);
    background: var(--needs-soft);
  }

  .note.sup {
    padding: var(--sp-3) var(--sp-4);
    border: 1px dashed var(--line-strong);
    border-radius: var(--radius);
  }

  .plain {
    margin: 0;
    padding-inline-start: var(--sp-5);
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    overflow-wrap: anywhere;
  }

  .empty {
    border: 1px dashed var(--line-strong);
    border-radius: var(--radius);
    padding: var(--sp-5);
    color: var(--text-dim);
  }

  .problem {
    color: var(--down);
  }

  footer p {
    margin: 0;
  }
</style>
