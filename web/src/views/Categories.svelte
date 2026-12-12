<script lang="ts">
  // Categories (FT-685): the areas tickets are filed under and their
  // sub-categories, with how many open tickets each has. Add, rename, hide and
  // show again. A sub-category's changes and every rename are plain signed-in
  // changes; adding, hiding or showing an area asks for a passkey check
  // (lib/categoryEdit.ts). Everything drawn is what the server sent.
  import { onMount } from 'svelte';
  import AddCategory from '../lib/AddCategory.svelte';
  import Empty from '../lib/Empty.svelte';
  import { areaCode, categories, isArea, loadCategories, type Category } from '../lib/categories.svelte';
  import { hideCategory, renameCategory, sayCategory, showCategory } from '../lib/categoryEdit';
  import { syncIndex } from '../lib/localIndex.svelte';
  import { status } from '../lib/status.svelte';

  /** The one thing open on the page: adding (under an area, or '' for a new one), renaming or hiding. */
  type Open = { what: 'add' | 'rename' | 'hide'; code: string };
  let open = $state<Open | null>(null);
  let name = $state('');
  let busy = $state('');
  let note = $state('');
  let problem = $state('');
  let problemAt = $state('');

  const list = $derived(categories.list ?? []);
  const byLabel = (a: Category, b: Category) => a.label.localeCompare(b.label);
  const subsOf = (area: string, hidden: boolean) =>
    list.filter((c) => !isArea(c) && areaCode(c.code) === area && c.hidden === hidden).sort(byLabel);
  const areas = $derived(list.filter((c) => isArea(c) && !c.hidden).sort(byLabel));
  /** Hidden ones: each hidden area, then the hidden sub-categories of areas still shown. */
  const hiddenAreas = $derived(list.filter((c) => isArea(c) && c.hidden).sort(byLabel));
  const hiddenSubs = $derived(list.filter((c) => !isArea(c) && c.hidden && areas.some((a) => a.code === areaCode(c.code))).sort(byLabel));
  const hiddenCount = $derived(list.filter((c) => c.hidden).length);
  const areaLabel = (code: string) => list.find((c) => c.code === areaCode(code))?.label ?? areaCode(code);

  /** An area's open tickets, its sub-categories' too. */
  const openIn = (area: Category) => list.filter((c) => areaCode(c.code) === area.code).reduce((n, c) => n + c.open, 0);
  const tickets = (n: number) => `${n} open`;

  onMount(() => void loadCategories());

  // a change notice on the stream: look again shortly (one look for a burst)
  $effect(() => {
    if (status.lastSeq === null) return;
    const t = setTimeout(() => void loadCategories(), 800);
    return () => clearTimeout(t);
  });

  const is = (what: Open['what'], code: string) => open?.what === what && open.code === code;

  function start(what: Open['what'], code: string) {
    open = { what, code };
    name = list.find((c) => c.code === code)?.label ?? '';
    note = '';
    problem = '';
  }

  function stop() {
    open = null;
    problem = '';
  }

  /** The change is in: say so, read the list again, and let the tickets' labels on this device follow. */
  function changed(text: string) {
    open = null;
    note = text;
    void syncIndex();
  }

  async function step(code: string, done: string, work: () => Promise<void>) {
    if (busy) return;
    busy = code;
    note = '';
    problem = '';
    problemAt = code;
    try {
      await work();
      changed(done);
    } catch (e) {
      problem = sayCategory(e);
    } finally {
      await loadCategories();
      busy = '';
    }
  }

  function rename(c: Category) {
    const to = name.trim();
    if (!to) return;
    if (to === c.label) return stop();
    void step(c.code, `Renamed to “${to}”.`, () => renameCategory(c, to));
  }

  const hide = (c: Category) => void step(c.code, `“${c.label}” is hidden. It is under Hidden, below.`, () => hideCategory(c.code));
  const show = (c: Category) => void step(c.code, `“${c.label}” is back.`, () => showCategory(c.code));

  const focusIn = (el: HTMLInputElement) => {
    el.focus();
    el.select();
  };
</script>

{#snippet row(c: Category, count: number)}
  <div class="row" data-category={c.code}>
    {#if is('rename', c.code)}
      <form
        class="edit"
        onsubmit={(e) => {
          e.preventDefault();
          rename(c);
        }}
      >
        <input
          type="text"
          aria-label={`New name for ${c.label}`}
          bind:value={name}
          maxlength="80"
          disabled={busy !== ''}
          autocomplete="off"
          onkeydown={(e) => e.key === 'Escape' && stop()}
          {@attach focusIn}
        />
        <button class="btn btn-primary" type="submit" disabled={busy !== '' || !name.trim()}>{busy === c.code ? 'Saving' : 'Save'}</button>
        <button class="btn" type="button" onclick={stop} disabled={busy !== ''}>Cancel</button>
      </form>
    {:else}
      <svelte:element this={isArea(c) ? 'h2' : 'span'} class="name" id={isArea(c) ? `cat-${c.code}` : undefined}>{c.label}</svelte:element>
      <span class="count" data-count>{tickets(count)}</span>
      <span class="acts">
        <button class="btn btn-quiet" type="button" aria-label={`Rename ${c.label}`} disabled={busy !== ''} onclick={() => start('rename', c.code)}>Rename</button>
        <button
          class="btn btn-quiet"
          type="button"
          aria-label={`Hide ${c.label}`}
          disabled={busy !== ''}
          onclick={() => (isArea(c) ? start('hide', c.code) : hide(c))}>Hide</button
        >
      </span>
    {/if}
  </div>
  {#if problem && problemAt === c.code}<p class="bad" role="alert">{problem}</p>{/if}
{/snippet}

{#snippet back(c: Category)}
  <button class="btn" type="button" aria-label={`Show ${c.label} again`} disabled={busy !== ''} onclick={() => show(c)}
    >{busy === c.code ? 'Showing' : isArea(c) ? 'Show again with Face ID' : 'Show again'}</button
  >
{/snippet}

<div class="page">
  <header>
    <div>
      <h1>Categories</h1>
      <p class="hint">Where tickets are filed: areas, and sub-categories under them.</p>
    </div>
    {#if categories.list && !is('add', '')}
      <button class="btn btn-primary" type="button" disabled={busy !== ''} onclick={() => start('add', '')}>Add area</button>
    {/if}
  </header>

  {#if note}<p class="note" role="status" data-categories-note>{note}</p>{/if}

  {#if categories.failed}
    <div class="stale" role="alert">
      <p>{categories.list ? 'Cannot read the latest. This list may be out of date.' : 'Cannot load the categories. Nothing is shown because nothing has been read.'}</p>
      <button class="btn" type="button" onclick={() => void loadCategories()}>Try again</button>
    </div>
  {/if}

  {#if is('add', '')}
    <AddCategory area="" onadded={(_, label) => changed(`Area “${label}” added.`)} oncancel={stop} />
  {/if}

  {#if !categories.list}
    {#if !categories.failed}<p class="hint" role="status">Loading</p>{/if}
  {:else}
    {#if list.length === 0}
      <Empty title="No categories yet" why="Add an area, like Home, then sub-categories under it. Until then every ticket is unsorted." />
    {/if}

    {#each areas as a (a.code)}
      {@const subs = subsOf(a.code, false)}
      <section class="area" aria-labelledby={is('rename', a.code) ? undefined : `cat-${a.code}`} aria-label={is('rename', a.code) ? a.label : undefined} data-area={a.code}>
        {@render row(a, openIn(a))}
        {#if is('hide', a.code)}
          <div class="ask" role="group" aria-label={`Hide ${a.label}`}>
            <p>
              Hide “{a.label}”{#if subs.length > 0}&nbsp;and its {subs.length === 1 ? 'sub-category' : `${subs.length} sub-categories`}{/if}? Tickets stay in it, but no new ones can be
              filed there.
            </p>
            <div class="acts">
              <button class="btn" type="button" onclick={stop} disabled={busy !== ''}>Cancel</button>
              <button class="btn btn-danger" type="button" onclick={() => hide(a)} disabled={busy !== ''}>{busy === a.code ? 'Hiding' : 'Hide with Face ID'}</button>
            </div>
          </div>
        {/if}
        {#if subs.length > 0}
          <ul>
            {#each subs as c (c.code)}<li>{@render row(c, c.open)}</li>{/each}
          </ul>
        {/if}
        {#if is('add', a.code)}
          <AddCategory area={a.code} onadded={(_, label) => changed(`“${label}” added under ${a.label}.`)} oncancel={stop} />
        {:else}
          <button class="btn btn-quiet addsub" type="button" aria-label={`Add sub-category to ${a.label}`} disabled={busy !== ''} onclick={() => start('add', a.code)}
            ><span aria-hidden="true">＋</span> Add sub-category</button
          >
        {/if}
      </section>
    {/each}

    <p class="hint" data-unsorted>Not in any category: {tickets(categories.unsortedOpen)}.</p>

    {#if hiddenCount > 0}
      <details data-hidden-categories>
        <summary>Hidden ({hiddenCount})</summary>
        <p class="hint">Not offered for new tickets. Tickets already there keep the name.</p>
        <ul>
          {#each hiddenAreas as a (a.code)}
            {@const subs = subsOf(a.code, true)}
            <li>
              <div class="row" data-category={a.code}>
                <span class="name">{a.label}</span>
                <span class="count">{tickets(openIn(a))}</span>
                <span class="acts">{@render back(a)}</span>
              </div>
              {#if problem && problemAt === a.code}<p class="bad" role="alert">{problem}</p>{/if}
              {#if subs.length > 0}
                <p class="hint under">With {subs.map((s) => s.label).join(', ')}. Show the area first, then each of these.</p>
              {/if}
            </li>
          {/each}
          {#each hiddenSubs as c (c.code)}
            <li>
              <div class="row" data-category={c.code}>
                <span class="name"><span class="dim">{areaLabel(c.code)} ›</span>&nbsp;{c.label}</span>
                <span class="count">{tickets(c.open)}</span>
                <span class="acts">{@render back(c)}</span>
              </div>
              {#if problem && problemAt === c.code}<p class="bad" role="alert">{problem}</p>{/if}
            </li>
          {/each}
        </ul>
      </details>
    {/if}
  {/if}
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    max-width: 46rem;
  }

  header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-3);
  }

  p {
    margin: 0;
  }

  .hint,
  .dim,
  .count {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .dim {
    font-weight: 400;
  }

  .note {
    color: var(--live);
  }

  .bad {
    color: var(--down);
    padding-bottom: var(--sp-2);
  }

  .stale {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-3) var(--sp-4);
    border: 1px solid var(--needs);
    border-radius: var(--radius);
    color: var(--needs);
  }

  .area {
    display: flex;
    flex-direction: column;
    padding: var(--sp-2) var(--sp-4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  li {
    border-top: 1px solid var(--line);
  }

  .area li {
    padding-left: var(--sp-4);
  }

  .row {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    min-height: 48px;
  }

  .name {
    flex: 1;
    min-width: 0;
    margin: 0;
    overflow-wrap: anywhere;
  }

  h2.name {
    font-size: var(--fs-l);
  }

  .count {
    white-space: nowrap;
  }

  .acts {
    display: flex;
    justify-content: flex-end;
    gap: var(--sp-1);
  }

  .row .btn-quiet {
    padding: 0 var(--sp-2);
    font-size: var(--fs-s);
  }

  .edit {
    display: flex;
    flex: 1;
    flex-wrap: wrap;
    gap: var(--sp-2);
    padding: var(--sp-2) 0;
  }

  .edit input {
    flex: 1 1 7rem;
    min-width: 0;
    min-height: 44px;
    padding: 0 var(--sp-3);
    font: inherit;
    font-size: 16px;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: var(--ink-3);
    color: var(--text);
  }

  .ask {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    margin-bottom: var(--sp-2);
    padding: var(--sp-3);
    border: 1px solid var(--down);
    border-radius: var(--radius-s);
  }

  .addsub {
    align-self: flex-start;
    padding: 0 var(--sp-2);
    font-size: var(--fs-s);
  }

  details .row {
    min-height: 60px;
  }

  details ul {
    margin-top: var(--sp-2);
  }

  summary {
    display: flex;
    align-items: center;
    min-height: 44px;
    cursor: pointer;
    color: var(--text-dim);
  }

  .under {
    padding-bottom: var(--sp-3);
  }
</style>
