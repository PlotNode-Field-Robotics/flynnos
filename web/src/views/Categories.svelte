<script lang="ts">
  // Categories (FT-685): the areas tickets are filed under and their
  // sub-categories, with how many open tickets each has. Add, rename, hide and
  // show again. A sub-category's changes and every rename are plain signed-in
  // changes; adding, hiding or showing an area asks for a passkey check
  // (lib/categoryEdit.ts). Everything drawn is what the server sent.
  import { onMount } from 'svelte';
  import AddCategory from '../lib/AddCategory.svelte';
  import { Unconfirmed } from '../lib/api';
  import { PlanDiffers } from '../lib/auth';
  import Empty from '../lib/Empty.svelte';
  import { areaCode, categories, isArea, loadCategories, type Category } from '../lib/categories.svelte';
  import { hideCategory, renameCategory, sayCategory, showCategory } from '../lib/categoryEdit';
  import { syncIndex } from '../lib/localIndex.svelte';
  import { navigateHref } from '../lib/router.svelte';
  import { status } from '../lib/status.svelte';

  /** The one thing open on the page: adding (under an area, or '' for a new one), renaming or hiding. Hiding an area keeps the sub-categories the prompt names. */
  type Open = { what: 'add' | 'rename'; code: string } | { what: 'hide'; code: string; subs: Category[] };
  let open = $state<Open | null>(null);
  let name = $state('');
  let busy = $state('');
  let note = $state('');
  let problem = $state('');
  /** The category the problem is drawn under, '' for the top of the page. */
  let problemAt = $state('');

  const list = $derived(categories.list ?? []);
  const byLabel = (a: Category, b: Category) => a.label.localeCompare(b.label);
  const subsOf = (area: string, hidden: boolean, from = list) =>
    from.filter((c) => !isArea(c) && areaCode(c.code) === area && c.hidden === hidden).sort(byLabel);
  const areas = $derived(list.filter((c) => isArea(c) && !c.hidden).sort(byLabel));
  /** Hidden ones: each hidden area, then every other hidden sub-category (its area is shown, or has no record any more). */
  const hiddenAreas = $derived(list.filter((c) => isArea(c) && c.hidden).sort(byLabel));
  const hiddenSubs = $derived(list.filter((c) => !isArea(c) && c.hidden && !hiddenAreas.some((a) => a.code === areaCode(c.code))).sort(byLabel));
  const areaGone = (code: string) => !list.some((c) => c.code === areaCode(code));
  const hiddenCount = $derived(list.filter((c) => c.hidden).length);
  const areaLabel = (code: string) => list.find((c) => c.code === areaCode(code))?.label ?? areaCode(code);

  /** An area's open tickets, its sub-categories' too. */
  const openIn = (area: Category) => list.filter((c) => areaCode(c.code) === area.code).reduce((n, c) => n + c.open, 0);
  const tickets = (n: number) => `${n} open`;
  const listOf = (category: string) => `/views?${new URLSearchParams({ kind: 'task', category })}`;

  function openList(e: MouseEvent, href: string) {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    navigateHref(href, 'tickets');
  }

  onMount(() => void loadCategories());

  // a change notice on the stream: look again shortly (one look for a burst)
  $effect(() => {
    if (status.lastSeq === null) return;
    const t = setTimeout(() => void loadCategories(), 800);
    return () => clearTimeout(t);
  });

  const is = (what: Open['what'], code: string) => open?.what === what && open.code === code;

  function start(what: 'add' | 'rename', code: string) {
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

  /** Draw the hide prompt for an area from a list just read. */
  function ask(code: string, rows: Category[]) {
    open = rows.some((c) => c.code === code && !c.hidden) ? { what: 'hide', code, subs: subsOf(code, false, rows) } : null;
  }

  /** Hide on an area: the list is read again first, so the prompt names all that goes with it. */
  async function startHide(a: Category) {
    if (busy) return;
    busy = a.code;
    note = '';
    problem = '';
    const rows = await loadCategories();
    busy = '';
    if (rows) return ask(a.code, rows);
    problemAt = a.code;
    problem = 'Cannot read the latest list, so nothing was hidden. Try again.';
  }

  async function step(code: string, done: string, work: () => Promise<void>) {
    if (busy) return;
    busy = code;
    note = '';
    problem = '';
    problemAt = code;
    let differs = false;
    try {
      await work();
      changed(done);
    } catch (e) {
      problem = sayCategory(e);
      differs = e instanceof PlanDiffers;
      // it may be done, and its row may have moved: said at the top, with nothing left open to press again
      if (e instanceof Unconfirmed) {
        open = null;
        problemAt = '';
      }
    } finally {
      const rows = await loadCategories();
      busy = '';
      // other sub-categories than the prompt named: ask again with the new ones
      if (differs) ask(code, rows ?? []);
    }
  }

  function rename(c: Category) {
    const to = name.trim();
    if (!to) return;
    if (to === c.label) return stop();
    void step(c.code, `Renamed to “${to}”.`, () => renameCategory(c, to));
  }

  const hide = (c: Category) => void step(c.code, `“${c.label}” is hidden. It is under Hidden, below.`, () => hideCategory(c.code));
  const hideArea = (a: Category, subs: Category[]) =>
    void step(a.code, `“${a.label}” is hidden. It is under Hidden, below.`, () => hideCategory(a.code, [a.id, ...subs.map((c) => c.id)]));
  const show = (c: Category) => void step(c.code, `“${c.label}” is back.`, () => showCategory(c.code));

  const focusIn = (el: HTMLInputElement) => {
    el.focus();
    el.select();
  };
</script>

<!-- the count opens those tickets; nothing to open is only said -->
{#snippet open_count(n: number, category: string)}
  {#if n > 0}<a href={listOf(category)} onclick={(e) => openList(e, listOf(category))}>{tickets(n)}</a>{:else}{tickets(n)}{/if}
{/snippet}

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
      <span class="count" data-count>{@render open_count(count, isArea(c) ? `${c.code}.*` : c.code)}</span>
      <span class="acts">
        <button class="btn btn-quiet" type="button" aria-label={`Rename ${c.label}`} disabled={busy !== '' || !c.id} onclick={() => start('rename', c.code)}>Rename</button>
        <button
          class="btn btn-quiet"
          type="button"
          aria-label={`Hide ${c.label}`}
          disabled={busy !== ''}
          onclick={() => (isArea(c) ? void startHide(c) : hide(c))}>Hide</button
        >
      </span>
    {/if}
  </div>
  {#if problem && problemAt === c.code}<p class="bad" role="alert">{problem}</p>{/if}
{/snippet}

{#snippet back(c: Category)}
  <button class="btn" type="button" aria-label={`Show ${c.label} again`} disabled={busy !== ''} onclick={() => show(c)}
    >{busy === c.code ? 'Showing' : isArea(c) ? 'Show again with passkey' : 'Show again'}</button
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

  {#if problem && problemAt === ''}<p class="bad" role="alert" data-categories-problem>{problem}</p>{/if}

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
        {#if open?.what === 'hide' && open.code === a.code}
          {@const going = open.subs}
          <div class="ask" role="group" aria-label={`Hide ${a.label}`}>
            <p>
              Hide “{a.label}”{#if going.length > 0}&nbsp;and its {going.length === 1 ? 'sub-category' : `${going.length} sub-categories`} ({going.map((c) => c.label).join(', ')}){/if}? Tickets stay in it, but no new ones can be
              filed there.
            </p>
            <div class="acts">
              <button class="btn" type="button" onclick={stop} disabled={busy !== ''}>Cancel</button>
              <button class="btn btn-danger" type="button" onclick={() => hideArea(a, going)} disabled={busy !== ''}>{busy === a.code ? 'Hiding' : 'Hide with passkey'}</button>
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

    <p class="hint" data-unsorted>Not in any category: {@render open_count(categories.unsortedOpen, 'unsorted')}.</p>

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
                <span class="count">{@render open_count(openIn(a), `${a.code}.*`)}</span>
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
                <span class="count">{@render open_count(c.open, c.code)}</span>
                <span class="acts">{#if !areaGone(c.code)}{@render back(c)}{/if}</span>
              </div>
              {#if areaGone(c.code)}<p class="hint under">Its area has no record, so it cannot be shown again here.</p>{/if}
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

  .count a,
  [data-unsorted] a {
    display: inline-flex;
    align-items: center;
    min-height: 44px;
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
