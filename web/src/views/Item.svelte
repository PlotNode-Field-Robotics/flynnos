<script lang="ts">
  // The item page, at a permanent address (/i/FT-21). It shows one item as
  // the server sends it (fields as text, never as HTML), who made it
  // and from what kind of source (F-065.2: a quiet mark, no banners), the
  // connected items and the history. Nothing is drawn that the server did not
  // send, so a field nobody set is simply not there (RL-16). A Codex article
  // (CDX-n) is read in the article reader (lib/Article.svelte) instead of the
  // plain field list.
  //
  // A ticket (FT-n, not an article) is edited in place (FT-542): the heading,
  // the fields its kind names (lib/ticketEdit.ts), close and reopen, and
  // comments. Each save is one command pinned to the version the page read;
  // when the ticket changed meanwhile the page reloads it, keeps what was
  // typed and says so in one line. Nothing is shown as saved until the server
  // has said it is.
  import type { Attachment } from 'svelte/attachments';
  import { ApiFailure } from '../lib/api';
  import Article from '../lib/Article.svelte';
  import Empty from '../lib/Empty.svelte';
  import HandOff from '../lib/HandOff.svelte';
  import Markdown from '../lib/Markdown.svelte';
  import {
    fieldText,
    getItem,
    blobHref,
    blobId,
    guessKind,
    isGuess,
    isMarked,
    markForClaude,
    PROV,
    readable,
    sizeText,
    WHAT,
    type ItemAttachment,
    type ItemResponse,
  } from '../lib/item';
  import { newKey } from '../lib/bulk';
  import { fetchRegistry, savedRegistry, type FieldDef } from '../lib/registry';
  import { hrefFor, itemHref, linkClick, openItem, route } from '../lib/router.svelte';
  import { status } from '../lib/status.svelte';
  import { MAX_SUBJECT } from '../lib/captureKeys.svelte';
  import {
    addComment,
    canEdit,
    draftOf,
    editableNames,
    editorFor,
    failText,
    isConflict,
    saveOp,
    titleField,
    updateOp,
    type Editor,
  } from '../lib/ticketEdit';

  const when = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

  type Load = { phase: 'loading' } | { phase: 'ok'; item: ItemResponse } | { phase: 'missing' } | { phase: 'failed' };
  let load = $state<Load>({ phase: 'loading' });

  // the newest answer wins; a change notice refreshes in place (no flash)
  let seq = 0;
  let shown: string | null = null;
  $effect(() => {
    const id = route.id;
    void status.lastSeq;
    if (!id) {
      load = { phase: 'missing' };
      return;
    }
    const mine = ++seq;
    if (shown !== id) load = { phase: 'loading' };
    getItem(id)
      .then((item) => {
        if (mine !== seq) return;
        shown = id;
        load = { phase: 'ok', item };
      })
      .catch((e: unknown) => {
        if (mine !== seq) return;
        shown = null;
        // 401 is handled once for the whole app (back to sign-in)
        load = e instanceof ApiFailure && (e.status === 404 || e.status === 400) ? { phase: 'missing' } : { phase: 'failed' };
      });
  });

  const item = $derived(load.phase === 'ok' ? load.item : null);
  const heading = $derived(item ? (item.title ?? item.id) : (route.id ?? 'Item'));

  // the kinds' field lists (status choices and the rest) come from the
  // registry: the copy on this device at once, then the server's
  let registry = $state(savedRegistry());
  $effect(() => {
    fetchRegistry()
      .then((r) => (registry = r))
      .catch(() => {
        // no registry: only the fields the item holds are offered
      });
  });
  const defs = $derived<FieldDef[]>(item ? (registry?.kinds.find((k) => k.name === item.kind)?.fields ?? []) : []);
  const editable = $derived(item ? canEdit(item) : false);
  const headField = $derived(item ? titleField(item, defs) : 'title');
  const names = $derived(item && editable ? editableNames(item, defs) : []);
  // the title is the heading; the other fields are the body
  const body = $derived(item ? item.fields.filter((f) => f.name !== headField && f.name !== 'title' && fieldText(f) !== '') : []);
  // editable fields nobody has set: offered as "add", never drawn as empty values
  const unset = $derived(names.filter((n) => !body.some((f) => f.name === n)));
  const comments = $derived(item?.comments ?? []);
  const guesses = $derived(body.filter(isGuess).length);
  // an answer without the list (an older server, a Codex article mock) has no files
  const files = $derived(item?.attachments ?? []);

  // "Read this for me": one tag, written through the Portal session. The
  // server says whether it worked; nothing is shown as marked until it has.
  let marking = $state<string | null>(null);
  let markNote = $state<{ blob: string; text: string; ok: boolean } | null>(null);
  const marked = $derived(item ? isMarked(item) : false);

  async function readThis(a: ItemAttachment) {
    if (!item || marking) return;
    marking = a.hash;
    markNote = null;
    try {
      await markForClaude(item.id, blobId(a), `portal-readme-${crypto.randomUUID()}`);
      markNote = { blob: a.hash, ok: true, text: 'Marked. Claude will read it the next time it looks.' };
      // the change notice refreshes the page; this makes it show at once
      const fresh = await getItem(item.id);
      if (route.id === fresh.id) load = { phase: 'ok', item: fresh };
    } catch (e: unknown) {
      const nothing = e instanceof ApiFailure && e.status === 422;
      markNote = {
        blob: a.hash,
        ok: false,
        text: nothing ? 'Only a photo or a PDF can be read.' : 'Could not mark it. Nothing was written. Try again.',
      };
    } finally {
      marking = null;
    }
  }

  // ---- editing (FT-542) ----

  /** The open editor: one field at a time, pinned to the version it was opened on. */
  type Editing = { name: string; draft: string; before: string; v: string };
  let editing = $state<Editing | null>(null);
  /** The one plain line about the last save, shown where it happened. */
  type Note = { where: string; state: 'saving' | 'saved' | 'failed' | 'conflict'; text: string };
  let note = $state<Note | null>(null);
  const saving = $derived(note?.state === 'saving');
  let commentDraft = $state('');
  /** One key per comment text until it is added, so a retry after a lost reply cannot add it twice. */
  let commentKey: { text: string; key: string } | null = null;

  const label = (name: string): string => {
    const s = name.replace(/_/g, ' ');
    return s.charAt(0).toUpperCase() + s.slice(1);
  };
  const defOf = (name: string): FieldDef | undefined => defs.find((d) => d.name === name);
  /** The choices of a list field, with the stored value kept even if the list no longer has it. */
  function choices(name: string, current: string): string[] {
    const opts = defOf(name)?.options ?? [];
    return current && !opts.includes(current) ? [current, ...opts] : opts;
  }

  /** Put the cursor in an editor when it opens. */
  const focusIn: Attachment<HTMLElement> = (el) => {
    el.focus();
  };

  /** How the open field is edited. Worked out as it is drawn, so the kind's choices show once the registry arrives. */
  function editorOf(e: Editing): Editor {
    if (e.name === headField) return 'text';
    return editorFor(e.name, defOf(e.name), item?.fields.find((x) => x.name === e.name), e.before);
  }

  function startEdit(name: string) {
    if (!item || saving) return;
    const f = item.fields.find((x) => x.name === name);
    const before = name === headField ? (item.title ?? draftOf(f)) : draftOf(f);
    editing = { name, draft: before, before, v: item.v };
    note = null;
  }

  function cancelEdit() {
    if (saving) return;
    editing = null;
  }

  function keys(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      cancelEdit();
    } else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void saveEdit();
    }
  }

  /** Read the item again and show it. Null when the read failed. */
  async function reload(id: string): Promise<ItemResponse | null> {
    try {
      const fresh = await getItem(id);
      if (route.id === fresh.id) load = { phase: 'ok', item: fresh };
      return fresh;
    } catch {
      return null;
    }
  }

  const CONFLICT = 'Someone else changed this ticket since you opened it. It is reloaded with their change; nothing of yours was saved.';

  async function saveEdit() {
    if (!item || !editing || saving) return;
    const e = editing;
    if (e.name === 'subject' && e.draft.trim().length > MAX_SUBJECT) {
      note = { where: e.name, state: 'failed', text: `The subject is at most ${MAX_SUBJECT} characters. Nothing was saved.` };
      return;
    }
    if (e.name === headField && e.draft.trim() === '') {
      note = { where: e.name, state: 'failed', text: 'The title cannot be empty. Nothing was saved.' };
      return;
    }
    const op = updateOp(item.id, e.v, e.name, editorOf(e), e.draft, e.before);
    if (!op) {
      editing = null;
      return;
    }
    note = { where: e.name, state: 'saving', text: 'Saving' };
    try {
      await saveOp(op, `edited ${e.name} on the ticket page`);
      const fresh = await reload(item.id);
      editing = null;
      note = { where: e.name, state: 'saved', text: fresh ? 'Saved.' : 'Saved. Reload to see it.' };
    } catch (err) {
      if (isConflict(err)) {
        // keep what was typed: the editor stays open, now pinned to the fresh version
        const fresh = await reload(item.id);
        // say what the other writer left, so a second save is not a blind overwrite
        let now = '';
        if (fresh && editing) {
          const f = fresh.fields.find((x) => x.name === e.name);
          now = e.name === headField ? (fresh.title ?? draftOf(f)) : draftOf(f);
          editing = { ...editing, v: fresh.v, before: now };
        }
        const shownNow = !fresh ? 'Reload to see it.' : now === '' ? 'Now: (not set).' : `Now: ${now.length > 200 ? `${now.slice(0, 200)}…` : now}`;
        note = { where: e.name, state: 'conflict', text: `${CONFLICT} ${shownNow} Your text is still in the box: save again to write it.` };
      } else {
        note = { where: e.name, state: 'failed', text: failText(err) };
      }
    }
  }

  async function toggleClosed() {
    if (!item || saving) return;
    const closing = !item.closed;
    const op = { op: closing ? 'close' : 'reopen', id: item.id, expected_version: item.v };
    note = { where: 'close', state: 'saving', text: closing ? 'Closing' : 'Reopening' };
    try {
      await saveOp(op, closing ? 'closed on the ticket page' : 'reopened on the ticket page');
      const fresh = await reload(item.id);
      const done = closing ? 'Closed.' : 'Reopened.';
      note = { where: 'close', state: 'saved', text: fresh ? done : `${done} Reload to see it.` };
    } catch (err) {
      if (isConflict(err)) {
        await reload(item.id);
        note = { where: 'close', state: 'conflict', text: `${CONFLICT} Look again, then press the button again if you still want to.` };
      } else {
        note = { where: 'close', state: 'failed', text: failText(err) };
      }
    }
  }

  async function sendComment(ev: SubmitEvent) {
    ev.preventDefault();
    const text = commentDraft.trim();
    if (!item || !text || saving) return;
    note = { where: 'comment', state: 'saving', text: 'Adding' };
    try {
      if (commentKey?.text !== text) commentKey = { text, key: newKey() };
      await addComment(item.id, text, commentKey.key);
      commentKey = null;
      commentDraft = '';
      const fresh = await reload(item.id);
      note = { where: 'comment', state: 'saved', text: fresh ? 'Comment added.' : 'Comment added. Reload to see it.' };
    } catch (err) {
      // the text stays in the box
      note = { where: 'comment', state: 'failed', text: failText(err) };
    }
  }
</script>

{#snippet noteLine(where: string)}
  {#if note && note.where === where}
    <p
      class="note"
      class:bad={note.state === 'failed' || note.state === 'conflict'}
      role={note.state === 'saving' || note.state === 'saved' ? 'status' : 'alert'}
      data-testid="save-note"
      data-state={note.state}
    >
      {note.text}
    </p>
  {/if}
{/snippet}

{#snippet fieldEditor(e: Editing)}
  <form
    class="editor"
    data-editor={e.name}
    onsubmit={(ev) => {
      ev.preventDefault();
      void saveEdit();
    }}
  >
    <label class="sr-only" for="edit-{e.name}">{label(e.name)}</label>
    {#if editorOf(e) === 'select'}
      <select id="edit-{e.name}" bind:value={e.draft} disabled={saving} onkeydown={keys} {@attach focusIn}>
        <option value="">(none)</option>
        {#each choices(e.name, e.before) as o (o)}<option value={o}>{o}</option>{/each}
      </select>
    {:else if editorOf(e) === 'markdown'}
      <textarea id="edit-{e.name}" bind:value={e.draft} rows="8" disabled={saving} autocapitalize="sentences" onkeydown={keys} {@attach focusIn}></textarea>
      <span class="hint">Markdown: **bold**, *italic*, - lists, # headings.</span>
    {:else if editorOf(e) === 'date'}
      <input id="edit-{e.name}" type="date" bind:value={e.draft} disabled={saving} onkeydown={keys} {@attach focusIn} />
    {:else}
      <input id="edit-{e.name}" type="text" bind:value={e.draft} disabled={saving} autocomplete="off" onkeydown={keys} {@attach focusIn} />
      {#if e.name === 'subject' && e.draft.length >= MAX_SUBJECT - 20}<span class="hint" class:over={e.draft.length >= MAX_SUBJECT} data-testid="subject-count" aria-live="polite">{e.draft.length}/{MAX_SUBJECT}</span>{/if}
      {#if editorOf(e) === 'tags'}<span class="hint">Separate tags with commas.</span>{/if}
    {/if}
    <div class="actions">
      <button class="btn btn-primary" type="submit" disabled={saving || (e.name === 'subject' && e.draft.trim().length > MAX_SUBJECT)}>{saving ? 'Saving' : 'Save'}</button>
      <button class="btn" type="button" onclick={cancelEdit} disabled={saving}>Cancel</button>
    </div>
  </form>
{/snippet}

<div class="page">
  {#if load.phase === 'loading'}
    <h1 class="mono">{route.id ?? 'Item'}</h1>
    <p class="hint" role="status">Loading</p>
  {:else if load.phase === 'missing'}
    <h1>Not found</h1>
    <p data-testid="item-missing">
      {#if route.id}There is no item <span class="mono">{route.id}</span>.{:else}This address is not an item.{/if}
    </p>
    <p><a href={hrefFor('search')} onclick={(e) => linkClick(e, 'search')}>Search</a></p>
  {:else if load.phase === 'failed'}
    <h1 class="mono">{route.id}</h1>
    <Empty title="Cannot read this item right now" why="The server did not answer. Reload to try again." />
  {:else if item}
    <header>
      <div class="line">
        <span class="id mono" data-testid="item-id">{item.id}</span>
        <span class="chip">{item.kind}</span>
        {#if item.closed}<span class="chip" data-testid="closed-chip">closed</span>{/if}
        <span class="prov" data-prov={item.provenance.prov} title={PROV[item.provenance.prov].means} data-testid="item-prov">
          Made by {PROV[item.provenance.prov].word}{item.provenance.prov === 'flynn' ? '' : `, ${item.provenance.by}`}
        </span>
      </div>
      {#if editable && editing && editing.name === headField}
        {@render fieldEditor(editing)}
      {:else}
        <div class="title">
          <h1>{heading}</h1>
          {#if editable}
            <button class="btn btn-quiet edit" type="button" aria-label="Edit title" disabled={saving} onclick={() => startEdit(headField)}>Edit</button>
          {/if}
        </div>
      {/if}
      {@render noteLine(headField)}
      {#if editable}
        <div class="actions">
          <button class="btn" type="button" data-testid="close-toggle" disabled={saving} onclick={() => void toggleClosed()}>
            {item.closed ? 'Reopen' : 'Close ticket'}
          </button>
        </div>
        {@render noteLine('close')}
      {/if}
      <p class="hint">
        Created {when.format(new Date(item.created))}. Updated {when.format(new Date(item.updated))}. Version
        <span class="mono">{item.v}</span>.
      </p>
    </header>

    {#if item.article}
      <!-- a Codex article reads as an article: a reading column, files, claims, versions -->
      <Article article={item.article} />
    {:else if body.length || unset.length}
      <section aria-labelledby="h-fields">
        <h2 id="h-fields">Details</h2>
        <dl>
          {#each body as f (f.name)}
            <div>
              <dt>
                <span>{label(f.name)}</span>
                {#if names.includes(f.name) && editing?.name !== f.name}
                  <button class="btn btn-quiet edit" type="button" aria-label="Edit {label(f.name)}" disabled={saving} onclick={() => startEdit(f.name)}>Edit</button>
                {/if}
              </dt>
              {#if editing && editing.name === f.name}
                <dd class="editing">{@render fieldEditor(editing)}</dd>
              {:else}
                <dd data-field={f.name} data-prov={f.prov ?? undefined} class:md={f.name === 'body' || f.type === 'markdown'}>
                  {#if f.name === 'body' || f.type === 'markdown'}
                    {#if guessKind(f) === 'guess'}
                      <div class="guess" data-testid="ai-guess" title="An AI guess: an agent wrote this. Not confirmed yet."><Markdown source={fieldText(f)} /></div>
                    {:else if guessKind(f) === 'unknown'}
                      <div class="guess" data-testid="unknown-source" title="Who wrote this is not known. Not confirmed."><Markdown source={fieldText(f)} /></div>
                    {:else}
                      <Markdown source={fieldText(f)} />
                    {/if}
                  {:else if guessKind(f) === 'guess'}<span class="guess" data-testid="ai-guess" title="An AI guess: an agent wrote this. Not confirmed yet.">{fieldText(f)}</span>{:else if guessKind(f) === 'unknown'}<span class="guess" data-testid="unknown-source" title="Who wrote this is not known. Not confirmed.">{fieldText(f)}</span>{:else}{fieldText(f)}{/if}
                </dd>
              {/if}
              {@render noteLine(f.name)}
            </div>
          {/each}
          {#if editing && editing.name !== headField && unset.includes(editing.name)}
            <div>
              <dt><span>{label(editing.name)}</span></dt>
              <dd class="editing">{@render fieldEditor(editing)}</dd>
              {@render noteLine(editing.name)}
            </div>
          {/if}
        </dl>
        {#if unset.some((n) => n !== editing?.name)}
          <div class="add" data-testid="add-fields">
            <span class="hint">Add</span>
            {#each unset.filter((n) => n !== editing?.name) as n (n)}
              <button class="btn btn-quiet" type="button" aria-label="Add {label(n)}" disabled={saving} onclick={() => startEdit(n)}>{label(n)}</button>
            {/each}
          </div>
        {/if}
        {#if guesses > 0}
          <p class="hint" data-testid="guess-note">
            A dotted underline is an AI guess or a value whose writer is not known, not confirmed. Accept or reject guesses in
            <a href="/review">Review</a>.
          </p>
        {/if}
      </section>
    {/if}

    {#if files.length}
      <section aria-labelledby="h-files">
        <h2 id="h-files">Files</h2>
        <ul class="rows" data-testid="attachments">
          {#each files as a (a.link)}
            <li data-attachment={a.link}>
              <!-- the server decides how a file is sent: types it can show are opened in a
                   new tab (sandboxed), everything else is saved -->
              {#if a.inline}
                <a class="file" href={blobHref(a.hash)} target="_blank" rel="noopener noreferrer" data-testid="attachment-open">{a.filename}</a>
              {:else}
                <a class="file" href={blobHref(a.hash)} download={a.filename} data-testid="attachment-download">{a.filename}</a>
              {/if}
              <span class="hint">{a.inline ? 'Open' : 'Download'}, {a.mime}, {sizeText(a.size)}</span>
              {#if a.caption}<span class="hint">{a.caption}</span>{/if}
              {#if readable(a)}
                {#if marked}
                  <span class="marked" data-testid="marked">Marked for Claude</span>
                {:else}
                  <button type="button" disabled={marking !== null} onclick={() => readThis(a)}>Read this for me</button>
                {/if}
              {/if}
              {#if markNote && markNote.blob === a.hash}
                <span class="hint" role="status" data-testid="mark-note" data-ok={markNote.ok}>{markNote.text}</span>
              {/if}
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if item.parent || item.children.length || item.links.length}
      <section aria-labelledby="h-links">
        <h2 id="h-links">Connected</h2>
        <ul class="rows">
          {#if item.parent}
            {@const p = item.parent}
            <li data-rel="parent">
              <span class="rel">Part of</span>
              <a class="mono" href={itemHref(p.id)} onclick={(e) => openItem(e, p.id)}>{p.id}</a>
              {p.title ?? p.kind}
            </li>
          {/if}
          {#each item.children as c (c.id)}
            <li data-rel="child">
              <span class="rel">Contains</span>
              <a class="mono" href={itemHref(c.id)} onclick={(e) => openItem(e, c.id)}>{c.id}</a>
              {c.title ?? c.kind}
            </li>
          {/each}
          {#each item.links as l, i (i)}
            <li data-rel="link">
              <span class="rel">{l.dir === 'out' ? l.ty : `${l.ty} (from)`}</span>
              {#if l.id}
                {@const lid = l.id}
                <a class="mono" href={itemHref(lid)} onclick={(e) => openItem(e, lid)}>{lid}</a>
                {l.title ?? l.kind}
              {:else}
                <span class="mono">{l.ref}</span> <span class="hint">outside</span>
              {/if}
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if editable || comments.length}
      <section aria-labelledby="h-comments">
        <h2 id="h-comments">Comments</h2>
        {#if comments.length === 0}
          <p class="quiet">No comments yet.</p>
        {:else}
          <ol class="comments">
            {#each comments as c (c.no)}
              <li data-testid="comment" data-prov={c.prov}>
                <div class="who">
                  <span class="prov" data-prov={c.prov} title={PROV[c.prov].means}>{PROV[c.prov].word}{c.prov === 'flynn' ? '' : `, ${c.by}`}</span>
                  <span class="hint">{when.format(new Date(c.t))}</span>
                </div>
                <p class="text">{c.body}</p>
              </li>
            {/each}
          </ol>
        {/if}
        {#if editable}
          <form class="editor" onsubmit={sendComment}>
            <label for="new-comment">Add a comment</label>
            <textarea id="new-comment" bind:value={commentDraft} rows="3" autocapitalize="sentences"></textarea>
            <div class="actions">
              <button class="btn btn-primary" type="submit" disabled={!commentDraft.trim() || saving}>
                {note?.where === 'comment' && saving ? 'Adding' : 'Add comment'}
              </button>
            </div>
            {@render noteLine('comment')}
          </form>
        {/if}
      </section>
    {/if}

    <!-- an idea cannot have children, a closed item takes no new ones, and only
         tickets (FT-) are handed off: the server refuses the rest -->
    {#if item.id.startsWith('FT-') && item.kind !== 'idea' && !item.closed}
      <HandOff id={item.id} />
    {/if}

    <section aria-labelledby="h-history">
      <h2 id="h-history">History</h2>
      {#if item.history.length === 0}
        <p class="quiet">No changes are recorded.</p>
      {:else}
        <ol class="history">
          {#each item.history as h (h.seq)}
            <li data-prov={h.prov} data-testid="history-row">
              <span class="what">{WHAT[h.what] ?? h.what}{h.fields.length ? `: ${h.fields.join(', ')}` : ''}</span>
              <span class="prov" data-prov={h.prov} title={PROV[h.prov].means}>{PROV[h.prov].word}{h.prov === 'flynn' ? '' : `, ${h.by}`}</span>
              <span class="hint">{when.format(new Date(h.t))}</span>
              {#each h.why as w, i (i)}<span class="why">{w}</span>{/each}
            </li>
          {/each}
        </ol>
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

  header {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  h1 {
    overflow-wrap: anywhere;
  }

  .line {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  .id {
    color: var(--live);
  }

  .chip {
    padding: 2px var(--sp-2);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  /* the quiet mark: dim text, a hairline; nothing louder than that */
  .prov {
    color: var(--text-dim);
    font-size: var(--fs-s);
    border-bottom: 1px dotted var(--line-strong);
  }

  /* an AI guess: a dotted underline on the value itself, nothing louder */
  .guess {
    text-decoration: underline dotted;
    text-underline-offset: 3px;
    text-decoration-thickness: 1px;
  }

  .file {
    overflow-wrap: anywhere;
  }

  .marked {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .hint.over {
    color: var(--down);
  }

  .hint,
  .quiet {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  section {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  dl {
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  dl div {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: var(--sp-2) var(--sp-3);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    border: 1px solid var(--line);
  }

  dt {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  dd {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  dd.editing,
  dd.md {
    white-space: normal;
  }

  .title {
    display: flex;
    align-items: flex-start;
    gap: var(--sp-2);
  }

  .title h1 {
    flex: 1;
    min-width: 0;
  }

  /* a quiet Edit: a full 44 px target where the pointer is a finger */
  .edit {
    flex: none;
    min-height: 32px;
    min-width: 44px;
    padding: 0 var(--sp-2);
    font-size: var(--fs-s);
  }

  .title .edit {
    min-height: 44px;
  }

  @media (pointer: coarse) {
    .edit {
      min-height: 44px;
    }
  }

  .editor {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    width: 100%;
  }

  .editor input,
  .editor select,
  .editor textarea {
    width: 100%;
    box-sizing: border-box;
    min-height: 44px;
    padding: var(--sp-2) var(--sp-3);
    /* 16 px at least: a phone does not zoom into a field it can read */
    font-size: max(16px, 1em);
    color: inherit;
    background: var(--ink-2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
  }

  .editor textarea {
    resize: vertical;
    min-height: 96px;
    line-height: 1.5;
  }

  .actions,
  .add {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  .note {
    margin: 0;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .note.bad {
    color: var(--down);
  }

  .rows,
  .history,
  .comments {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .comments li {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    padding: var(--sp-2) var(--sp-3);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    border: 1px solid var(--line);
  }

  .who {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-1) var(--sp-3);
    align-items: baseline;
  }

  .text {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .rows li {
    min-height: 44px;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  .rel {
    color: var(--text-dim);
    min-width: 7ch;
  }

  .history li {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--sp-1) var(--sp-3);
    padding-bottom: var(--sp-2);
    border-bottom: 1px solid var(--line);
  }

  .why {
    flex-basis: 100%;
    color: var(--text-dim);
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }
</style>
