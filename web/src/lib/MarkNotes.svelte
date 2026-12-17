<script lang="ts">
  // "Your notes" for the open page (FT-716): the note on the whole page, then
  // the marks in page order, then the ones that need a look because their words
  // are gone. The line at the top says what is true about saving. It is drawn
  // on the right under "On this page" on a wide window, and in a sheet on a
  // phone.
  import NoteField from './NoteField.svelte';
  import { discard, marks, type Entry, pageNoteOf, refOf, removeMark, resolve, retry, saveLine, setNote, setPageNote, unsent, type Card, type Lost, type Mark } from './marks.svelte';

  let {
    target,
    all,
    cards,
    lost,
    editing,
    onedit,
    onshow,
    onplace,
    sheet = false,
  }: {
    target: string;
    all: Mark[];
    cards: Card[];
    lost: Lost[];
    /** The mark whose note is being written. */
    editing: string | null;
    onedit: (id: string | null) => void;
    /** Go to a mark on the page and light it. */
    onshow: (id: string) => void;
    /** Place again: the person picks new words on the page. */
    onplace: (id: string) => void;
    /** Drawn in a sheet that already has the title. */
    sheet?: boolean;
  } = $props();

  const line = $derived(saveLine());
  const pageNote = $derived(pageNoteOf(all, target));
  let active = $state<string | null>(null);

  const KIND: Record<string, string> = { yellow: 'y', green: 'g', blue: 'b', note: 'y', bold: 'x', underline: 'x' };
  const NAME: Record<string, string> = { bold: 'Bold', underline: 'Underlined', yellow: 'Yellow', green: 'Green', blue: 'Blue', note: 'Note' };

  /** Changes that are set aside or in conflict and that no card above shows: a removal, or one that hangs on a mark never made. */
  const shown = $derived(new Set([...cards.map((c) => c.m.id), ...lost.map((x) => x.m.id), ...(pageNote ? [pageNote.id] : [])]));
  const apart = $derived(marks.entries.filter((e) => e.state !== 'waiting' && !shown.has(e.id)));
  const aboutWords = (e: Entry) => {
    const q = e.fields?.quote ?? marks.server.find((x) => x.id === e.id)?.quote;
    return q ? `“${q.length > 60 ? `${q.slice(0, 60)}…` : q}”` : 'a mark';
  };

  function pick(id: string) {
    active = id;
    onshow(id);
  }
</script>

{#snippet trouble(id: string)}
  {#each unsent(id).filter((e) => e.state !== 'waiting') as e (e.n)}
    {#if e.state === 'conflict'}
      <div class="alert" role="group" aria-label="Changed on another device">
        <p>This note was changed on another device. Choose which to keep.</p>
        <p class="two"><b>Yours</b> {e.set?.note}</p>
        <p class="two"><b>Theirs</b> {e.theirs}</p>
        <button type="button" class="act" onclick={() => resolve(e.n, 'mine')}>Keep mine</button>
        <button type="button" class="act" onclick={() => resolve(e.n, 'theirs')}>Keep theirs</button>
      </div>
    {:else}
      <div class="alert">
        <p>{e.why}</p>
        <button type="button" class="act" onclick={retry}>Try again</button>
        <button type="button" class="act" onclick={() => discard(e.n)}>Discard</button>
      </div>
    {/if}
  {/each}
{/snippet}

<section class="notes" aria-labelledby="mk-h" data-testid="mark-notes">
  <div class="head" class:alone={sheet}>
    <h2 id="mk-h" class:sr={sheet}>Your notes</h2>
    <div class="line" class:own={line.text !== 'Saved'}>
      <span class="state" class:bad={line.text === 'Not saved'} role="status" data-testid="mark-state">{line.text}</span>
      {#if line.retry}<button type="button" class="act" onclick={retry}>Try again</button>{/if}
    </div>
  </div>

  <div class="pn">
    <NoteField
      value={pageNote?.note ?? ''}
      label="Note on this page"
      placeholder="A note on this page"
      oncommit={(t) => setPageNote(target, t)}
      who={() => ({ k: `page:${target}`, target, mark: pageNote?.id ?? null })}
    />
  </div>
  {#if pageNote}{@render trouble(pageNote.id)}{/if}

  <ul class="list">
    {#each cards as c (refOf(c.m))}
      <li class={`nt ${KIND[c.m.style] ?? 'x'}`} class:on={active === refOf(c.m)} data-mark={refOf(c.m)}>
        <button type="button" class="q" onclick={() => pick(refOf(c.m))}>
          {#if c.n !== null}<span class="num" aria-hidden="true">{c.n}</span>{/if}
          <span class="sr">{NAME[c.m.style]}{c.n !== null ? `, note ${c.n}` : ''}: </span>{c.m.quote}
        </button>
        {#if editing === refOf(c.m)}
          <NoteField
            value={c.m.note ?? ''}
            label="Note on these words"
            placeholder="Your note"
            focus
            oncommit={(t) => setNote(c.m.id, t)}
            who={() => ({ k: `mark:${refOf(c.m)}`, target, mark: c.m.id })}
            onleave={() => onedit(null)}
          />
        {:else if c.m.note}
          <p class="body">{c.m.note}</p>
        {/if}
        {@render trouble(c.m.id)}
        {#if (active === refOf(c.m) || sheet) && editing !== refOf(c.m)}
          <p class="row">
            <button type="button" class="act" onclick={() => onedit(refOf(c.m))}>{c.m.note ? 'Edit note' : 'Add a note'}</button>
            <button type="button" class="act" onclick={() => removeMark(c.m.id)}>Remove</button>
          </p>
        {/if}
      </li>
    {/each}
    {#each lost as x (x.m.id)}
      <li class="nt r" data-mark={x.m.id} data-testid="mark-lost">
        <p class="body">Needs a look: {x.why === 'many' ? 'these words are on the page more than once' : 'these words are gone from the page'}</p>
        <p class="body old">“{x.m.quote}”</p>
        {#if x.m.note}<p class="body">{x.m.note}</p>{/if}
        {@render trouble(x.m.id)}
        <p class="row">
          <button type="button" class="act" onclick={() => onplace(x.m.id)}>Place again</button>
          <button type="button" class="act" onclick={() => removeMark(x.m.id)}>Delete</button>
        </p>
      </li>
    {/each}
  </ul>
  {#each apart as e (e.n)}
    <div class="alert" role="group" aria-label="Not saved" data-testid="mark-apart">
      <p>
        {#if e.op === 'void'}Removing {aboutWords(e)} did not go through.{:else}A change to {aboutWords(e)} did not go through.{/if}
        {e.why ?? ''}
      </p>
      {#if e.state === 'conflict'}
        <button type="button" class="act" onclick={() => resolve(e.n, 'mine')}>Keep mine</button>
        <button type="button" class="act" onclick={() => resolve(e.n, 'theirs')}>Keep theirs</button>
      {:else}
        <button type="button" class="act" onclick={retry}>Try again</button>
        <button type="button" class="act" onclick={() => discard(e.n)}>Discard</button>
      {/if}
    </div>
  {/each}
  {#if cards.length === 0 && lost.length === 0 && !pageNote && marks.state === 'ready'}
    <p class="empty">Select words on the page to mark them.</p>
  {/if}
</section>

<style>
  .notes {
    min-width: 0;
  }

  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    justify-content: space-between;
    gap: 0 var(--sp-2);
    margin: 0 0 var(--sp-2);
  }

  h2 {
    margin: 0;
    font-size: var(--fs-l);
  }

  .line {
    display: flex;
    align-items: baseline;
    gap: var(--sp-2);
    margin-left: auto;
  }

  /* anything but a plain Saved gets a line of its own, so nothing wraps in a narrow panel */
  .line.own {
    flex-basis: 100%;
    margin-left: 0;
  }

  .head.alone {
    justify-content: flex-end;
  }

  .state {
    color: var(--text-dim);
    font-size: var(--fs-s);
    font-weight: 400;
  }

  .state.bad {
    color: var(--needs);
  }

  .pn {
    margin: 0 0 var(--sp-3);
  }

  .list {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  .nt {
    margin: 0 0 var(--sp-2);
    padding: 0 var(--sp-3) var(--sp-2) 0;
    border-left: 3px solid #ffd646;
    border-radius: 0 var(--radius-s) var(--radius-s) 0;
    background: rgb(255 255 255 / 0.04);
    font-size: var(--fs-m);
    line-height: 1.45;
  }

  .nt.g {
    border-color: #3ddc97;
  }

  .nt.b {
    border-color: #569cff;
  }

  .nt.x {
    border-color: var(--text-dim);
  }

  .nt.r {
    padding-top: var(--sp-2);
    border-color: var(--needs);
  }

  .nt.on {
    background: var(--live-soft);
  }

  .q {
    display: block;
    width: 100%;
    min-height: 44px;
    padding: var(--sp-2) 0 var(--sp-1) var(--sp-3);
    border: 0;
    background: none;
    color: var(--text-dim);
    font: inherit;
    font-size: var(--fs-s);
    text-align: left;
    overflow-wrap: anywhere;
  }

  .num {
    display: inline-grid;
    place-items: center;
    width: 17px;
    height: 17px;
    margin-right: var(--sp-1);
    border-radius: 50%;
    background: #ffd646;
    color: #14161c;
    font-size: 11px;
    font-weight: 700;
  }

  .body {
    margin: 0;
    padding: 0 0 var(--sp-1) var(--sp-3);
    color: var(--text);
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }

  .old {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .nt :global(textarea) {
    margin: 0 0 0 var(--sp-3);
    width: calc(100% - var(--sp-3));
  }

  .row {
    margin: 0;
    padding-left: var(--sp-3);
  }

  .act {
    min-height: 44px;
    margin-right: var(--sp-3);
    padding: 0;
    border: 0;
    background: none;
    color: var(--live);
    font: inherit;
    font-size: var(--fs-s);
  }

  .act:hover {
    text-decoration: underline;
  }

  .alert {
    margin: var(--sp-1) 0 0 var(--sp-3);
    padding: var(--sp-2);
    border: 1px solid var(--needs);
    border-radius: var(--radius-s);
    font-size: var(--fs-s);
  }

  .alert p {
    margin: 0 0 var(--sp-1);
  }

  .two {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .empty {
    margin: var(--sp-2) 0 0;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
</style>
