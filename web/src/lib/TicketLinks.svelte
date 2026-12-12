<script lang="ts">
  // What an item is connected to: its parent, what it contains and its links,
  // each read as words from this item's side. On a ticket (FT-690) it also
  // adds a link, removes one and sets the parent epic. Every write is handed
  // to the page (`save`), which plans and applies it, says how it went and
  // reads the ticket again; nothing is shown as changed before that.
  import type { Attachment } from 'svelte/attachments';
  import KindIcon from './KindIcon.svelte';
  import type { ItemLink, ItemResponse } from './item';
  import { choiceKey, choicesFor, linkable, linkOp, linkWords, phrase } from './links';
  import { matchEpics, openEpics } from './epics';
  import { searchItems } from './find';
  import { allItems, localIndex, openIndex, syncIndex, type IndexItem } from './localIndex.svelte';
  import { itemHref, openItem } from './router.svelte';
  import { codeWord, TONE } from './ticketEdit';
  import { statusGroup } from './tickets';

  let {
    item,
    editable = false,
    busy = false,
    save,
  }: {
    item: ItemResponse;
    /** Offer adding, removing and the parent epic. */
    editable?: boolean;
    busy?: boolean;
    /** Write one op; resolves true when the server took it. */
    save?: (op: Record<string, unknown>, doing: string, done: string) => Promise<boolean>;
  } = $props();

  const uid = $props.id();
  const HITS = 8;

  let open = $state<'link' | 'parent' | null>(null);
  // a closed ticket starts no link and does not move (the server refuses both);
  // a link it has can still be taken off
  const canChange = $derived(editable && !item.closed);
  const canLink = $derived(canChange && (item.link_choices?.length ?? 0) > 0);
  const empty = $derived(!item.parent && item.children.length === 0 && item.links.length === 0);

  // the search and the epics come from the copy on this device
  $effect(() => {
    if (open) void openIndex().then(() => syncIndex());
  });
  const items = $derived.by(() => {
    void localIndex.version;
    return open ? allItems() : [];
  });

  /** Put the cursor in a box when it opens. */
  const focusIn: Attachment<HTMLElement> = (el) => {
    el.focus();
  };

  // ---- adding a link ----

  let words = $state('');
  let far = $state<IndexItem | null>(null);
  let relation = $state('');
  const hits = $derived(open === 'link' ? searchItems(linkable(items, item), { scope: 'all', text: words.trim() }, HITS) : []);
  /** How an item is linked already, in words ('' when it is not). */
  const already = (id: string): string =>
    item.links
      .filter((l) => l.id === id)
      .map(linkWords)
      .join(', ');
  const choices = $derived(far ? choicesFor(item, far.id) : []);
  const choice = $derived(choices.find((c) => choiceKey(c) === relation));

  function openLink() {
    words = '';
    far = null;
    open = 'link';
  }

  function pick(i: IndexItem) {
    // the loose relation is the one that is never wrong, so it is the start
    const c = choicesFor(item, i.id);
    relation = choiceKey(c.find((x) => x.ty === 'relates') ?? c[0]!);
    far = i;
  }

  async function addLink(e: SubmitEvent) {
    e.preventDefault();
    if (!far) {
      // Enter in the search box takes the best match
      if (hits[0]) pick(hits[0]);
      return;
    }
    if (!choice || busy || !save) return;
    if (await save(linkOp(item.id, choice, far.id), 'Adding', 'Link added.')) open = null;
  }

  async function removeLink(l: ItemLink) {
    if (!l.link || busy || !save) return;
    if (!confirm(`Remove this link from ${item.id}?\n\n${linkWords(l)} ${l.id ?? l.ref ?? ''} ${l.title ?? ''}`.trim())) return;
    await save({ op: 'unlink', link: l.link }, 'Removing', 'Link removed.');
  }

  // ---- the parent epic ----

  let parent = $state('');
  let epicWords = $state('');
  /** The parent the picker was opened on, and the ticket's version then. */
  let opened = { parent: '', v: '' };
  const epics = $derived(openEpics(items).filter((e) => e.id !== item.id));
  const epicChoices = $derived(matchEpics(epics, epicWords, parent));
  /** The parent it has now, when the list does not hold it (closed, not an epic, or not on this device). */
  const other = $derived(item.parent && !epicChoices.some((e) => e.id === item.parent?.id) ? item.parent : null);

  function openParent() {
    parent = item.parent?.id ?? '';
    epicWords = '';
    opened = { parent, v: item.v };
    open = 'parent';
  }

  async function saveParent(e: SubmitEvent) {
    e.preventDefault();
    if (busy || !save || parent === (item.parent?.id ?? '')) return;
    // any other edit since is no matter; a parent someone else set since is a conflict, not overwritten
    const v = opened.parent === (item.parent?.id ?? '') ? item.v : opened.v;
    const op = { op: 'move', id: item.id, expected_version: v, parent: parent || null };
    if (await save(op, 'Saving', parent ? 'Parent epic saved.' : 'Parent epic cleared.')) open = null;
    // refused: the page has read the ticket again, so a second try is on what it shows now
    else opened = { parent: item.parent?.id ?? '', v: item.v };
  }
</script>

<!-- a connected ticket's status as a word pill (FT-673) -->
{#snippet peerStatus(kind: string | undefined, st: string | null | undefined, closed: boolean | undefined)}
  {#if st || closed}
    {@const tone = (st ? (statusGroup(kind ?? '', st) ?? TONE[st]) : null) ?? (closed ? 'done' : 'todo')}
    <span class="st" data-testid="link-status" data-tone={tone} data-code={st ?? 'closed'}>{st ? codeWord(st) : 'Closed'}</span>
  {/if}
{/snippet}

<!-- one connected item as a row of the grid: relation · kind icon · id · title (one line, the whole
     title on hover) · status pill · remove. Every cell is always there, so the columns line up. -->
{#snippet peerRow(rel: string, relText: string, id: string, kind: string | undefined, title: string | null | undefined, st: string | null | undefined, closed: boolean | undefined, l: ItemLink | null)}
  {@const name = title ?? kind ?? ''}
  <li data-rel={rel}>
    <span class="rel">{relText}</span>
    <span class="lk" data-testid={kind ? 'link-kind' : undefined} data-kind={kind}>{#if kind}<KindIcon {kind} size={14} />{/if}</span>
    <a class="mono lid" href={itemHref(id)} onclick={(e) => openItem(e, id)}>{id}</a>
    <span class="lt" title={name}>{name}</span>
    <span class="ls">{@render peerStatus(kind, st, closed)}</span>
    {@render remove(l)}
  </li>
{/snippet}

{#snippet remove(l: ItemLink | null)}
  <span class="lx">
    {#if l && editable && l.removable && l.link}
      <button class="x" type="button" title="Remove this link" aria-label="Remove link: {linkWords(l)} {l.id ?? l.ref}" disabled={busy} onclick={() => void removeLink(l)}>✕</button>
    {/if}
  </span>
{/snippet}

{#if editable && item.closed}
  <p class="hint" data-testid="links-closed">This ticket is closed. Reopen it to add a link or change its parent epic.</p>
{:else if editable}
  <div class="acts">
    {#if canLink}
      <button class="btn" type="button" data-testid="add-link" aria-expanded={open === 'link'} disabled={busy} onclick={() => (open === 'link' ? (open = null) : openLink())}>Add link</button>
    {/if}
    <button class="btn" type="button" data-testid="set-parent" aria-expanded={open === 'parent'} disabled={busy} onclick={() => (open === 'parent' ? (open = null) : openParent())}
      >{item.parent ? 'Change parent epic' : 'Set parent epic'}</button
    >
  </div>
{/if}

{#if canLink && open === 'link'}
  <form class="box" aria-label="Add link" data-testid="link-form" onsubmit={addLink}>
    {#if !far}
      <label class="field">
        <span class="lbl">Ticket or article</span>
        <input type="search" bind:value={words} placeholder="Find by words or id" autocomplete="off" autocapitalize="none" {@attach focusIn} />
      </label>
      {#if hits.length}
        <ul class="hits" aria-label="Matches">
          {#each hits as h (h.id)}
            <li>
              <button type="button" onclick={() => pick(h)}>
                <KindIcon kind={h.kind} size={14} />
                <span class="mono">{h.id}</span>
                <span class="lt" title={h.title}>{h.title || '(untitled)'}</span>
                {#if already(h.id)}<span class="hint">{already(h.id)}</span>{/if}
                {@render peerStatus(h.kind, h.status, undefined)}
              </button>
            </li>
          {/each}
        </ul>
      {:else if words.trim()}
        <span class="hint" role="status">{localIndex.state === 'syncing' && localIndex.count === 0 ? 'Getting the list of items' : 'Nothing on this device matches.'}</span>
      {/if}
    {:else}
      <div class="far" data-testid="link-far">
        <KindIcon kind={far.kind} size={14} />
        <span class="mono">{far.id}</span>
        <span class="lt" title={far.title}>{far.title || '(untitled)'}</span>
        <button class="btn btn-quiet" type="button" disabled={busy} onclick={() => (far = null)}>Pick another</button>
      </div>
      <label class="field">
        <span class="lbl">How they relate</span>
        <select bind:value={relation} {@attach focusIn}>
          {#each choices as c (choiceKey(c))}
            <option value={choiceKey(c)}>{phrase(c.says)}</option>
          {/each}
        </select>
      </label>
      {#if choice}<span class="hint" data-testid="link-says">{item.id} {choice.says} {far.id}</span>{/if}
    {/if}
    <div class="acts">
      {#if far}<button class="btn btn-primary" type="submit" disabled={busy || !choice}>Save link</button>{/if}
      <button class="btn btn-quiet" type="button" disabled={busy} onclick={() => (open = null)}>Cancel</button>
    </div>
  </form>
{:else if canChange && open === 'parent'}
  <form class="box" aria-label="Parent epic" data-testid="parent-form" onsubmit={saveParent}>
    <label class="field">
      <span class="lbl">Find an epic</span>
      <input type="search" bind:value={epicWords} placeholder="Words or id" autocomplete="off" autocapitalize="none" {@attach focusIn} />
    </label>
    <div class="field">
      <label class="lbl" for="{uid}-epic">Parent epic</label>
      <select id="{uid}-epic" bind:value={parent}>
        <option value="">No epic</option>
        {#if other}<option value={other.id}>{other.id} · {other.title ?? other.kind}</option>{/if}
        {#each epicChoices as e (e.id)}
          <option value={e.id}>{e.id} · {e.title || '(untitled)'}</option>
        {/each}
      </select>
      {#if epics.length === 0}<span class="hint">No other open epics on this device.</span>{/if}
    </div>
    <div class="acts">
      <button class="btn btn-primary" type="submit" disabled={busy || parent === (item.parent?.id ?? '')}>Save parent</button>
      <button class="btn btn-quiet" type="button" disabled={busy} onclick={() => (open = null)}>Cancel</button>
    </div>
  </form>
{/if}

{#if empty}
  <p class="hint">No links.</p>
{:else}
  <ul class="links" class:editable>
    {#if item.parent}
      {@const p = item.parent}
      {@render peerRow('parent', 'Part of', p.id, p.kind, p.title, p.status, p.closed, null)}
    {/if}
    {#each item.children as c (c.id)}
      {@render peerRow('child', 'Contains', c.id, c.kind, c.title, c.status, c.closed, null)}
    {/each}
    {#each item.links as l, i (l.link ?? i)}
      {#if l.id}
        {@render peerRow('link', linkWords(l), l.id, l.kind, l.title, l.status, l.closed, l)}
      {:else}
        <li data-rel="link">
          <span class="rel">{linkWords(l)}</span>
          <span class="lk"></span>
          <span class="mono lt ext" title={l.ref}>{l.ref}</span>
          <span class="ls hint">outside</span>
          {@render remove(l)}
        </li>
      {/if}
    {/each}
  </ul>
{/if}

<style>
  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  /* 44 px with a mouse too (web/STYLE.md): the ticket page makes its own
     buttons smaller on a desktop, and `button` here outranks that rule */
  .acts > button.btn,
  .far > button.btn {
    min-height: 44px;
  }

  .box {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    padding: var(--sp-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
    background: var(--ink-2);
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    min-width: 0;
  }

  .lbl,
  .hint {
    margin: 0;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  input,
  select {
    width: 100%;
    box-sizing: border-box;
    min-height: 44px;
    padding: 6px var(--sp-3);
    /* 16 px at least: a phone does not zoom into a field it can read */
    font-size: max(16px, 1em);
    color: inherit;
    background: var(--ink-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
  }

  .hits {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  .hits button,
  .far {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    width: 100%;
    min-height: 44px;
  }

  .hits button {
    padding: 0 var(--sp-2);
    border: 0;
    border-top: 1px solid var(--line);
    background: none;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .hits button:hover {
    background: var(--ink-3);
  }

  .hits .lt,
  .far .lt {
    flex: 1;
  }

  .mono {
    font-family: var(--font-mono);
    font-size: var(--fs-s);
  }

  /* the links grid: relation · kind icon · id · title · status · remove, the
     columns lined up across rows (subgrid); a long title stays on one line and
     ends in an ellipsis, the whole title in its hover */
  .links {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    grid-template-columns: max-content 16px max-content minmax(0, 1fr) max-content max-content;
    column-gap: var(--sp-2);
  }

  .links li {
    display: grid;
    grid-column: 1 / -1;
    grid-template-columns: subgrid;
    align-items: center;
    min-height: 44px;
  }

  .rel {
    color: var(--text-dim);
    min-width: 7ch;
  }

  .lk {
    display: inline-flex;
    color: var(--text-dim);
  }

  .lt {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .ext {
    grid-column: span 2;
  }

  .ls {
    justify-self: end;
  }

  .x {
    width: 44px;
    height: 44px;
    border: 0;
    border-radius: var(--radius-s);
    background: none;
    color: var(--text-dim);
    font: inherit;
    cursor: pointer;
  }

  .x:hover {
    color: var(--down);
    background: var(--down-soft);
  }

  .x:disabled {
    cursor: not-allowed;
    opacity: 0.55;
  }

  .st {
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    font-weight: 500;
    border: 1px solid var(--line-strong);
    border-radius: 5px;
    padding: 1px 6px;
    white-space: nowrap;
  }

  .st[data-tone='backlog'],
  .st[data-tone='canceled'] {
    color: var(--text-faint);
  }

  .st[data-tone='active'] {
    color: var(--live);
    border-color: color-mix(in srgb, var(--live) 45%, transparent);
  }

  .st[data-tone='waiting'] {
    color: var(--needs);
    border-color: color-mix(in srgb, var(--needs) 45%, transparent);
  }

  .st[data-tone='done'] {
    color: var(--up);
    border-color: color-mix(in srgb, var(--up) 40%, transparent);
  }

  /* a narrow box (a phone, a slim pane): the relation goes above its item */
  @container (max-width: 560px) {
    .links {
      grid-template-columns: 16px max-content minmax(0, 1fr) max-content max-content;
    }

    .links li {
      padding: var(--sp-1) 0;
      border-bottom: 1px solid var(--line);
    }

    .rel {
      grid-column: 1 / 5;
      font-size: var(--fs-s);
    }

    .lx {
      grid-column: 5;
      grid-row: 1 / 3;
    }
  }
</style>
