<script lang="ts">
  // "Notes about this" (FT-865, mockup 2): the notes linked to an item with
  // `about`, on a ticket, a Codex page, an asset or a device. The item's own
  // text and comments are not touched; its notes sit in their own folded
  // section. Who wrote each note is on screen (Flynn, or "Agent:" and the
  // name). "+ Note about this" writes a note of Flynn's already linked to the
  // item; it then shows here and on the Notes screen. Nothing is made up: with
  // no notes it says so (RL-16).
  import { plainPreview } from './plain';
  import { failText, tagsOf } from './ticketEdit';
  import { byWords, createNote, getNotes, heading, whenWords, type NoteList } from './notes';
  import { hrefFor, linkClick } from './router.svelte';

  // level: the heading level, so it sits right under the page's own headings (h3 in a device pane)
  let { id, title = 'Notes', level = 2 }: { id: string; title?: string; level?: 2 | 3 } = $props();

  let list = $state<NoteList | null>(null);
  let failed = $state(false);
  let reload = $state(0);
  let open = $state(true);
  let writing = $state(false);
  let draft = $state('');
  let tags = $state('');
  let busy = $state(false);
  let problem = $state('');

  $effect(() => {
    const about = id;
    void reload;
    const ctl = new AbortController();
    getNotes({ about }, ctl.signal).then(
      (l) => {
        list = l;
        failed = false;
      },
      () => {
        if (!ctl.signal.aborted) failed = true;
      },
    );
    return () => ctl.abort();
  });

  const mine = $derived(list?.notes.filter((n) => n.mine).length ?? 0);
  const theirs = $derived((list?.notes.length ?? 0) - mine);

  async function save() {
    if (!draft.trim()) {
      problem = 'Write something first.';
      return;
    }
    busy = true;
    problem = '';
    try {
      await createNote(draft, tagsOf(tags), id);
      draft = '';
      tags = '';
      writing = false;
      reload += 1;
    } catch (e) {
      problem = failText(e);
    } finally {
      busy = false;
    }
  }
</script>

<section class="notes-about" aria-labelledby={`notes-about-${id}`} data-testid="notes-about">
  <div class="head">
    <svelte:element this={`h${level}`} class="nh" id={`notes-about-${id}`}>
      <button class="fold" type="button" aria-expanded={open} onclick={() => (open = !open)}>
        {title}
        {#if list && list.notes.length > 0}
          <span class="dim">{list.notes.length} · {mine} yours, {theirs} {theirs === 1 ? 'agent' : 'agents'}</span>
        {/if}
      </button>
    </svelte:element>
    <button class="btn" type="button" disabled={busy} onclick={() => ((writing = !writing), (open = true))} aria-expanded={writing}>+ Note about this</button>
  </div>
  {#if open}
    {#if writing}
      <div class="write">
        <label class="field">
          <span>Note about {id}</span>
          <textarea bind:value={draft} rows="5" maxlength="65536" {@attach (el) => el.focus()}></textarea>
        </label>
        <label class="field">
          <span>Tags, with commas between</span>
          <input type="text" bind:value={tags} maxlength="400" autocomplete="off" />
        </label>
        <div class="actions">
          <button class="btn btn-primary" type="button" disabled={busy} onclick={save}>Save note</button>
          <button class="btn btn-quiet" type="button" disabled={busy} onclick={() => (writing = false)}>Cancel</button>
        </div>
        {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
      </div>
    {/if}
    {#if failed}
      <p class="problem" role="alert">The notes about this could not be loaded.</p>
    {:else if list === null}
      <p class="dim" role="status">Loading notes.</p>
    {:else if list.notes.length === 0}
      <p class="dim">No notes about this yet.</p>
    {:else}
      <ul class="rows">
        {#each list.notes as n (n.id)}
          <li>
            <a class="row" href={hrefFor('notes', null, n.id)} onclick={(e) => linkClick(e, 'notes', null, n.id)}>
              <span class="top">
                <span class="title">{heading(n)}</span>
                <span class="by" class:agent={!n.mine}>{byWords(n)}</span>
                <span class="mono dim">{n.id}</span>
                <span class="when dim">{whenWords(n.updated_ms)}</span>
              </span>
              {#if n.preview}<span class="preview">{plainPreview(n.preview)}</span>{/if}
            </a>
          </li>
        {/each}
      </ul>
    {/if}
  {/if}
</section>

<style>
  .notes-about {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
  }

  .fold {
    display: inline-flex;
    align-items: baseline;
    gap: var(--sp-2);
    min-height: 44px;
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--text);
    font: inherit;
    cursor: pointer;
  }

  .nh {
    margin: 0;
    font-size: var(--fs-l);
  }

  .dim {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .mono {
    font-family: var(--font-mono);
  }

  .write {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  textarea,
  input {
    min-height: 44px;
    font-size: 16px;
    padding: var(--sp-2) var(--sp-3);
    color: var(--text);
    background: var(--ink-2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    font-family: inherit;
  }

  .actions {
    display: flex;
    gap: var(--sp-2);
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
    gap: 2px;
    min-height: 44px;
    padding: var(--sp-2) var(--sp-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    color: var(--text);
  }

  .row:hover {
    background: var(--ink-3);
  }

  .top {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  .title {
    font-weight: 650;
  }

  .when {
    margin-inline-start: auto;
  }

  .by {
    padding: 0 var(--sp-2);
    border: 1px solid var(--up);
    border-radius: 999px;
    color: var(--up);
    font-size: var(--fs-s);
  }

  .by.agent {
    border-color: var(--doing);
    color: var(--doing);
  }

  .preview {
    color: var(--text-dim);
    font-size: var(--fs-s);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .problem {
    margin: 0;
    color: var(--down);
  }
</style>
