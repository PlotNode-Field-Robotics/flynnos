<script lang="ts">
  // Find: one box that answers from the index kept on this device, with answer
  // cards, and offers to capture what was typed. Used inside the palette (with
  // commands) and as the Search screen (without). Nothing here invents a row:
  // every card is a row of the local index, and its footer says how fresh the
  // copy is.
  import { isEnabled, actions, shortcutLabel, type ActionSpec } from './actions.svelte';
  import { ApiFailure, confirmed, postJson } from './api';
  import { keyFor, markUncertain, MAX_SUBJECT, maybeFiled, settle } from './captureKeys.svelte';
  import { day, parseQuery, searchItems } from './find';
  import { itemHref, openItem } from './router.svelte';
  import { allItems, localIndex, openIndex, syncIndex, type IndexItem } from './localIndex.svelte';

  let {
    commands = false,
    onrun,
    inputLabel = 'Find or capture',
  }: {
    /** Also list matching commands (the palette does; the Search screen does not). */
    commands?: boolean;
    /** Called just before a command runs (the palette closes itself). */
    onrun?: () => void;
    inputLabel?: string;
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
  const hits = $derived.by(() => {
    void localIndex.version;
    return searchItems(allItems(), parsed);
  });
  const card = $derived<IndexItem | null>(hits[0] ?? null);
  const others = $derived(hits.slice(1));

  const cmds = $derived.by((): ActionSpec[] => {
    if (!commands || (parsed.scope !== 'all' && parsed.scope !== 'commands')) return [];
    const needle = parsed.text.toLowerCase();
    const list = actions()
      .filter((a) => isEnabled(a) && a.label.toLowerCase().includes(needle))
      .sort((a, b) => a.label.localeCompare(b.label));
    // with words typed in plain mode only a few commands, so items lead
    return parsed.scope === 'all' && needle ? list.slice(0, 4) : list;
  });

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
      type="search"
      placeholder={commands ? 'Find, capture, or > for commands' : 'Find an item'}
      autocomplete="off"
      autocapitalize="off"
      spellcheck="false"
      enterkeyhint="go"
    />
  </label>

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
        <h2>{card.title || card.id}</h2>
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

    {#if others.length || cmds.length}
      <ul class="rows">
        {#each others as h (h.id)}
          <li>
            <a href={itemHref(h.id)} data-find-row data-find-item={h.id} onclick={(e) => {
              onrun?.();
              openItem(e, h.id);
            }}>
              <span class="id mono">{h.id}</span>
              <span class="t">{h.title || h.id}</span>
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
    {:else if !card && parsed.text && !canCapture}
      <p class="none">Nothing matches.</p>
    {:else if !card && !parsed.text && parsed.scope !== 'all'}
      <p class="none">Type after the prefix.</p>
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

  .rows button:has(kbd) {
    justify-content: space-between;
  }
</style>
