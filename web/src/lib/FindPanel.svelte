<script lang="ts">
  // Find: one box that answers at once from the index kept on this device
  // (ids, titles, tags), then from the server's search of bodies and comments,
  // and offers to capture what was typed. Used inside the palette (with
  // commands) and as the Search screen (without). Nothing here invents a row:
  // every row is from the local index or the server's answer, and the footer
  // says how fresh the copy is.
  import { onMount, untrack } from 'svelte';
  import { isPlace, reveal } from './anchor';
  import { isEnabled, actions, shortcutLabel, type ActionSpec } from './actions.svelte';
  import { ApiFailure, confirmed, postJson } from './api';
  import { keyFor, markUncertain, MAX_SUBJECT, maybeFiled, settle } from './captureKeys.svelte';
  import { day, parseQuery, searchItems } from './find';
  import { itemHref, navigateHref, openItem, route } from './router.svelte';
  import { allItems, localIndex, openIndex, syncIndex, type IndexItem } from './localIndex.svelte';
  import {
    asWords,
    groupLabel,
    MAX_SEARCH,
    narrowFrom,
    narrowHref,
    pieces,
    searchServer,
    TYPES,
    type Narrow,
    type SearchAnswer,
    type SearchHit,
    wordsFrom,
  } from './searchApi';

  let {
    commands = false,
    onrun,
    inputLabel = 'Find or capture',
    keep = false,
  }: {
    /** Also list matching commands (the palette does; the Search screen does not). */
    commands?: boolean;
    /** Called just before a command runs (the palette closes itself). */
    onrun?: () => void;
    inputLabel?: string;
    /** Keep the words and the chosen filters in the address, so a link or a reload runs them. */
    keep?: boolean;
  } = $props();

  let input: HTMLInputElement | undefined = $state();
  let root: HTMLDivElement | undefined = $state();
  let query = $state('');

  /** Empty the box and put the cursor in it. */
  export function focus(clear = true) {
    if (clear) {
      query = '';
      cap.phase = 'idle';
    }
    input?.focus();
  }

  $effect(() => {
    void openIndex().then(() => syncIndex());
  });

  const parsed = $derived(parseQuery(query));
  let narrow = $state<Narrow>({ type: '', state: '' });
  onMount(() => {
    if (keep) narrow = narrowFrom(location.search);
  });
  function choose(next: Partial<Narrow>) {
    narrow = { ...narrow, ...next };
    if (keep) keepAddress();
  }

  // replaced, never pushed: Back leaves the screen, not one letter
  const keepAddress = () => history.replaceState(history.state, '', narrowHref(location.pathname, narrow, query));

  // a link, a reload or a step to this screen: the box takes the address's words
  $effect(() => {
    void route.n;
    void route.search;
    if (keep) untrack(() => (query = wordsFrom(location.search)));
  });

  // ---- the server's search ----
  let found = $state<{ key: string; answer: SearchAnswer } | null>(null);
  let searchState = $state<'idle' | 'searching' | 'offline' | 'failed'>('idle');

  const ask = $derived(parsed.scope === 'commands' || parsed.text.length < 2 || parsed.text.length > MAX_SEARCH ? '' : parsed.text);
  // a typed prefix (t:, n:) says more than the chip
  const types = $derived(parsed.scope === 'tickets' ? 'tickets' : parsed.scope === 'notes' ? 'codex' : narrow.type);
  const asked = $derived(`${types} ${narrow.state} ${ask}`);
  // The copy on this device cannot be narrowed, so a narrowed search shows the
  // server's rows only; with no answer to be had, the copy's rows come back.
  const narrowed = $derived(!!(narrow.type || narrow.state) && !!ask && searchState !== 'offline' && searchState !== 'failed');
  const hits = $derived.by(() => {
    void localIndex.version;
    return narrowed ? [] : searchItems(allItems(), parsed);
  });
  const card = $derived<IndexItem | null>(hits[0] ?? null);
  const others = $derived(hits.slice(1));

  $effect(() => {
    const q = ask;
    const only = types;
    const state = narrow.state;
    const key = asked;
    if (!q) {
      found = null;
      searchState = 'idle';
      return;
    }
    const ctl = new AbortController();
    // a pause in typing, not a request per key
    const wait = setTimeout(async () => {
      searchState = 'searching';
      try {
        const answer = await searchServer(q, only ? [only] : [], state, ctl.signal);
        if (ctl.signal.aborted) return;
        found = { key, answer };
        searchState = 'idle';
      } catch (e) {
        if (ctl.signal.aborted) return;
        found = null;
        // 404 and 501: this server has no search yet; 401: signing out
        if (e instanceof ApiFailure) searchState = [401, 404, 501].includes(e.status) ? 'idle' : 'failed';
        else searchState = 'offline';
      }
    }, 200);
    return () => {
      clearTimeout(wait);
      ctl.abort();
    };
  });

  // what the copy on this device already shows is not listed twice
  const groups = $derived.by(() => {
    if (!found || found.key !== asked) return [];
    const shown = new Set(hits.map((h) => h.id));
    return found.answer.groups
      .map((g) => ({ ...g, hits: g.hits.filter((h) => !shown.has(h.id)) }))
      .filter((g) => g.hits.length > 0);
  });
  // an id typed for an item the copy does not hold
  const jump = $derived(found && found.key === asked && !card ? found.answer.jump : null);

  const cmds = $derived.by((): ActionSpec[] => {
    if (!commands || (parsed.scope !== 'all' && parsed.scope !== 'commands')) return [];
    const needle = parsed.text.toLowerCase();
    const list = actions()
      .filter((a) => isEnabled(a) && a.label.toLowerCase().includes(needle))
      .sort((a, b) => a.label.localeCompare(b.label));
    // with words typed in plain mode only a few commands, so items lead
    return parsed.scope === 'all' && needle ? list.slice(0, 4) : list;
  });

  // the server has answered these words and nothing at all matched them
  const nothing = $derived(
    !!ask && searchState === 'idle' && found?.key === asked && !card && !jump && !others.length && !cmds.length && !groups.length,
  );

  // ---- capture ----
  const cap = $state({
    phase: 'idle' as 'idle' | 'sending' | 'done' | 'failed',
    text: '',
    id: null as string | null,
    replayed: false,
    why: '',
  });

  const canCapture = $derived(parsed.scope === 'all' && parsed.text.length > 0);
  const tooLong = $derived(parsed.text.length > MAX_SUBJECT);

  // A try that may have been filed keeps its key (captureKeys.svelte.ts), so a
  // retry of the same text cannot file it twice; other text warns about it.
  const warn = $derived(maybeFiled(parsed.text));

  // typing again after a finished or failed capture starts a new one
  $effect(() => {
    if (parsed.text !== cap.text && cap.phase !== 'sending') cap.phase = 'idle';
  });

  async function capture() {
    if (!canCapture || tooLong || cap.phase === 'sending') return;
    const text = parsed.text;
    const key = keyFor(text);
    cap.text = text;
    cap.phase = 'sending';
    try {
      const r = await confirmed(
        postJson<{ created?: string[]; replayed?: boolean }>('/capture', {
          subject: text,
          idempotency_key: key,
        }),
      );
      settle(text);
      cap.id = r.created?.[0] ?? null;
      cap.replayed = r.replayed === true;
      cap.phase = 'done';
      void syncIndex();
    } catch (e) {
      cap.phase = 'failed';
      // a plain refusal wrote nothing; a lost answer, a server error, 408 and 429 may have (FT-1524)
      if (e instanceof ApiFailure && e.status !== 408 && e.status !== 429) {
        // signed out says nothing of an earlier try: its key is kept
        if (e.status !== 401) settle(text);
        cap.why = e.status === 401 ? 'You are signed out.' : `The server refused it (${e.code}).`;
      } else {
        markUncertain(text, key);
        cap.why = 'It may not have been sent. Trying again is safe: it cannot be filed twice.';
      }
    }
  }

  // ---- keys ----
  function rowsIn(): HTMLElement[] {
    return root ? [...root.querySelectorAll<HTMLElement>('[data-find-row]')] : [];
  }

  function onkey(e: KeyboardEvent) {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      const all = rowsIn();
      if (all.length === 0) return;
      e.preventDefault();
      const at = all.indexOf(document.activeElement as HTMLElement);
      const to = e.key === 'ArrowDown' ? at + 1 : at - 1;
      if (to < 0) input?.focus();
      else all[Math.min(to, all.length - 1)]?.focus();
    } else if (e.key === 'Enter' && document.activeElement === input) {
      e.preventDefault();
      // the best match, else the first command; never the capture button: a write needs a deliberate press
      const best = root?.querySelector<HTMLElement>('[data-find-open]');
      (best ?? rowsIn().find((r) => !r.hasAttribute('data-find-do')))?.click();
    }
  }

  /** The part of its item a hit is in; a device's address takes none. */
  const placeOf = (h: SearchHit) => (!h.href && !h.id.startsWith('DV-') && isPlace(h.anchor) ? h.anchor : null);
  const hrefOf = (h: SearchHit) => {
    const place = placeOf(h);
    return h.href ?? (place ? `${itemHref(h.id)}#${place}` : itemHref(h.id));
  };

  // a help page opens at its own address, and a hit inside an item at that part
  function openHit(e: MouseEvent, h: SearchHit) {
    const place = placeOf(h);
    if (!h.href && !place) return openItem(e, h.id);
    if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    navigateHref(hrefOf(h));
    if (place) reveal(place);
  }

  function run(a: ActionSpec) {
    onrun?.();
    void a.run();
  }

  const age = $derived.by(() => {
    if (localIndex.syncedAt === null) return null;
    const d = new Date(localIndex.syncedAt);
    return `${d.toISOString().slice(0, 10)} ${d.toISOString().slice(11, 16)} UTC`;
  });

  const note = $derived.by(() => {
    if (localIndex.state === 'error') {
      return age
        ? `The index could not be brought up to date. Searching the copy from ${age}.`
        : 'The index could not be loaded.';
    }
    if (localIndex.state === 'unavailable') return 'The server has no index to give yet, so only commands work.';
    if (localIndex.state === 'syncing' && localIndex.count === 0) return 'Loading the index';
    if (localIndex.state === 'offline') {
      return age
        ? `Offline. Searching the copy from ${age}.`
        : 'Offline, and no copy of the index is on this device yet.';
    }
    if (localIndex.count === 0) return localIndex.state === 'ok' ? 'The index is empty.' : null;
    return `${localIndex.count} items in the index on this device${age ? `, synced ${age}` : ''}.`;
  });
</script>

<!-- the keys live on the wrapper: arrows move between rows, Enter opens the best match -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="find" bind:this={root} onkeydown={onkey}>
  <label class="field">
    <span class="sr-only">{inputLabel}</span>
    <input
      bind:this={input}
      bind:value={query}
      oninput={() => keep && keepAddress()}
      type="search"
      placeholder={commands ? 'Find, capture, or > for commands' : 'Find an item'}
      autocomplete="off"
      autocapitalize="off"
      spellcheck="false"
      enterkeyhint="go"
    />
  </label>

  {#if ask || narrow.type || narrow.state}
    <div class="narrow" role="group" aria-label="Narrow the search">
      <button type="button" aria-pressed={!narrow.type} onclick={() => choose({ type: '' })}>All</button>
      {#each TYPES as t (t)}
        <button type="button" data-find-type={t} aria-pressed={narrow.type === t} onclick={() => choose({ type: narrow.type === t ? '' : t })}>{groupLabel(t)}</button>
      {/each}
      {#each ['open', 'closed'] as const as s (s)}
        <button type="button" data-find-state={s} aria-pressed={narrow.state === s} onclick={() => choose({ state: narrow.state === s ? '' : s })}>{s === 'open' ? 'Open' : 'Closed'}</button>
      {/each}
    </div>
  {/if}

  <div class="results">
    {#if card}
      <section class="card" aria-label="Best match" data-find-card={card.id}>
        <div class="line">
          <a class="id mono" href={itemHref(card.id)} onclick={(e) => {
            onrun?.();
            openItem(e, card.id);
          }}
          data-find-open>{card.id}</a>
          <span class="chip">{card.kind}</span>
          {#if card.status}<span class="chip live">{card.status}</span>{/if}
        </div>
        <h2>{asWords(card.title) || card.id}</h2>
        <dl>
          {#if day(card.updated)}
            <div><dt>Updated</dt><dd>{day(card.updated)}</dd></div>
          {/if}
          {#if card.v}
            <div><dt>Version</dt><dd class="mono">{card.v}</dd></div>
          {/if}
          {#if card.tags.length}
            <div><dt>Tags</dt><dd>{card.tags.join(', ')}</dd></div>
          {/if}
        </dl>
        <p class="src">From the index on this device.</p>
      </section>
    {/if}

    {#if jump}
      <ul class="rows" aria-label="The item with this id">
        <li>
          <a href={itemHref(jump.id)} data-find-row data-find-open data-find-jump={jump.id} onclick={(e) => {
            onrun?.();
            openItem(e, jump.id);
          }}>
            <span class="id mono">{jump.id}</span>
            <span class="t">{asWords(jump.title) || jump.id}</span>
            {#if jump.status}<span class="chip">{jump.status}</span>{/if}
          </a>
        </li>
      </ul>
    {/if}

    {#if others.length || cmds.length}
      <ul class="rows">
        {#each others as h (h.id)}
          <li>
            <a href={itemHref(h.id)} data-find-row data-find-item={h.id} onclick={(e) => {
              onrun?.();
              openItem(e, h.id);
            }}>
              <span class="id mono">{h.id}</span>
              <span class="t">{asWords(h.title) || h.id}</span>
              {#if h.status}<span class="chip">{h.status}</span>{/if}
            </a>
          </li>
        {/each}
        {#each cmds as a (a.id)}
          <li>
            <button type="button" data-find-row data-palette-item={a.id} onclick={() => run(a)}>
              <span>{a.label}</span>
              {#if a.shortcut}<kbd class="kbd">{shortcutLabel(a.shortcut)}</kbd>{/if}
            </button>
          </li>
        {/each}
      </ul>
    {:else if !card && !groups.length && !jump && parsed.text && !canCapture}
      <p class="none">Nothing matches.</p>
    {:else if !card && !parsed.text && parsed.scope !== 'all'}
      <p class="none">Type after the prefix.</p>
    {/if}

    {#each groups as g (g.type)}
      <section aria-label={`${groupLabel(g.type)} with these words`} data-find-group={g.type}>
        <h3>{groupLabel(g.type)} <span class="count">{g.count}</span></h3>
        <ul class="rows">
          {#each g.hits as h (h.id)}
            <li>
              <a class="hit" href={hrefOf(h)} data-find-row data-find-hit={h.id} onclick={(e) => {
                onrun?.();
                openHit(e, h);
              }}>
                <span class="line">
                  {#if !h.href}<span class="id mono">{h.id}</span>{/if}
                  <span class="t">{asWords(h.title) || h.id}</span>
                  {#if h.status}<span class="chip">{h.status}</span>{/if}
                  {#if h.unconfirmed}<span class="chip">unconfirmed</span>{/if}
                </span>
                {#if h.snippet}
                  <span class="snippet">{#if h.where}<span class="where">{`${asWords(h.where)}: `}</span>{/if}{#each pieces(h.snippet, h.marks) as p, i (i)}{#if p.mark}<mark>{p.text}</mark>{:else}{p.text}{/if}{/each}</span>
                {/if}
              </a>
            </li>
          {/each}
        </ul>
      </section>
    {/each}

    {#if found && found.key === asked && found.answer.titles_only}
      <p class="none">Only titles were searched: the server's search reached its memory limit.</p>
    {/if}

    {#if ask && searchState === 'offline'}
      <p class="none">Offline: only ids, titles and tags on this device are searched.</p>
    {:else if ask && searchState === 'failed'}
      <p class="none">The search of bodies and comments did not answer.</p>
    {:else if ask && searchState === 'searching'}
      <p class="none">Searching bodies and comments</p>
    {/if}

    {#if nothing && canCapture}
      <p class="none" role="status" data-testid="find-nothing">Nothing found.</p>
    {/if}

    {#if canCapture}
      <section class="card capture" aria-label="Capture this" data-find-capture>
        <h2>Capture this</h2>
        <p class="text">{parsed.text}</p>
        {#if cap.phase === 'done'}
          <p role="status" class="ok">
            {cap.replayed ? 'Already captured' : 'Captured'}{cap.id ? ` as ${cap.id}` : ''}. It is an idea ticket in the inbox.
          </p>
        {:else}
          {#if cap.phase === 'failed'}<p role="alert" class="bad">{cap.why}</p>{/if}
          {#if warn}<p class="bad" role="status">An earlier try, “{warn}”, may have been filed. Search for it before capturing again.</p>{/if}
          {#if tooLong}<p class="bad">Too long: {MAX_SUBJECT} characters at most.</p>{/if}
          <button
            class="btn btn-primary"
            type="button"
            data-find-row
            data-find-do="capture"
            disabled={tooLong || cap.phase === 'sending'}
            onclick={() => void capture()}
          >
            {cap.phase === 'sending' ? 'Sending' : cap.phase === 'failed' ? 'Try again' : 'Capture it'}
          </button>
        {/if}
      </section>
    {/if}
  </div>

  {#if note}<p class="note" role="status">{note}</p>{/if}
</div>

<style>
  .find {
    display: flex;
    flex-direction: column;
    min-height: 0;
    gap: var(--sp-3);
  }

  .field {
    display: block;
  }

  /* one line that scrolls sideways, so a phone keeps its rows */
  .narrow {
    display: flex;
    flex-shrink: 0;
    gap: var(--sp-2);
    overflow-x: auto;
  }

  .narrow button {
    flex-shrink: 0;
    min-height: 44px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: transparent;
    color: var(--text-dim);
  }

  .narrow button[aria-pressed='true'] {
    border-color: var(--live);
    color: var(--text);
  }

  input {
    width: 100%;
    min-height: 44px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-2);
    /* 16px so iOS does not zoom on focus */
    font-size: max(16px, 1rem);
  }

  .results {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    overflow: auto;
    min-height: 0;
  }

  .card {
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
    background: var(--ink-2);
    padding: var(--sp-3) var(--sp-4);
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .line {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  h2 {
    overflow-wrap: anywhere;
  }

  dl {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2) var(--sp-5);
    margin: 0;
  }

  dl div {
    display: flex;
    gap: var(--sp-2);
  }

  dt {
    color: var(--text-dim);
  }

  dd {
    margin: 0;
  }

  .chip {
    padding: 2px var(--sp-2);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    color: var(--text-dim);
    font-size: var(--fs-s, 0.85em);
  }

  .chip.live {
    border-color: var(--live);
    color: var(--text);
  }

  .id {
    color: var(--live);
  }

  .src,
  .note,
  .none {
    margin: 0;
    color: var(--text-dim);
  }

  .text {
    margin: 0;
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }

  .ok {
    margin: 0;
  }

  .bad {
    margin: 0;
    color: var(--down);
  }

  .capture .btn {
    align-self: flex-start;
    min-height: 44px;
  }

  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
  }

  .rows li + li {
    border-top: 1px solid var(--line);
  }

  .rows a,
  .rows button {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    width: 100%;
    min-height: 52px;
    padding: var(--sp-2) var(--sp-4);
    background: transparent;
    border: 0;
    text-align: left;
    color: inherit;
    text-decoration: none;
  }

  .rows .t {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .rows a:hover,
  .rows a:focus-visible,
  .rows button:hover,
  .rows button:focus-visible {
    background: var(--ink-3);
  }

  h3 {
    margin: 0 0 var(--sp-2);
    font-size: var(--fs-s, 0.85em);
    color: var(--text-dim);
  }

  .count {
    font-weight: normal;
  }

  .rows a.hit {
    flex-direction: column;
    align-items: stretch;
    gap: 2px;
  }

  .hit .line {
    flex-wrap: nowrap;
    gap: var(--sp-3);
  }

  .hit .t {
    min-width: 0;
  }

  .snippet {
    color: var(--text-dim);
    font-size: var(--fs-s, 0.85em);
    overflow-wrap: anywhere;
  }

  .where {
    font-style: italic;
  }

  mark {
    background: transparent;
    color: var(--live);
    font-weight: 600;
  }

  .rows button:has(kbd) {
    justify-content: space-between;
  }
</style>
