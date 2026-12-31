<script lang="ts">
  // Notes (FT-863, F-085, mockups 1 and 3): the list on the left and the open
  // note on the right on a computer; on a phone the list, then one note full
  // screen. Filters: All, Mine (Flynn wrote it), Agents, For me (an agent's
  // note written for him). Tags only, no folders.
  //
  // Who wrote a note is always on screen, and is the server's word (`author`),
  // never the page's. An agent's note is labelled as one wherever it shows.
  // Nothing here rewrites anyone's words: the only change made without the
  // editor is a tick box, flipped by Flynn himself, and that changes only the
  // box (RL-18). Nothing is made up: an empty list says why (RL-16).
  import { plainPreview } from '../lib/plain';
  import { onMount, untrack } from 'svelte';
  import ItemSearch from '../lib/ItemSearch.svelte';
  import Markdown from '../lib/Markdown.svelte';
  import { ApiFailure } from '../lib/api';
  import { allItems, localIndex, openIndex, syncIndex, type IndexItem } from '../lib/localIndex.svelte';
  import {
    WHO_CHIPS,
    byWords,
    createNote,
    flipTick,
    getNote,
    getNotes,
    heading,
    holdDraft,
    linkAbout,
    makeTicket,
    pieces,
    sparkedFor,
    takeDraft,
    unlinkAbout,
    updateNote,
    whenWords,
    type Note,
    type NoteList,
    type NoteRow,
    type Who,
  } from '../lib/notes';
  import { guardLeave, hrefFor, itemHref, linkClick, navigate, openItem, route } from '../lib/router.svelte';
  import { beforeSignedOut, status } from '../lib/status.svelte';
  import { failText, tagsOf } from '../lib/ticketEdit';
  import { forgottenText } from '../lib/item';
  import { addAll, pick } from '../lib/upload';

  let who = $state<Who>('all');
  let tag = $state('');
  let query = $state('');
  let archived = $state(false);
  let list = $state<NoteList | null>(null);
  let listFailed = $state(false);
  /** Bumped to read the list again after a change. */
  let reload = $state(0);
  /** The search and filters the list on screen was read with. */
  let listFor = '';

  let one = $state<Note | null>(null);
  let oneState = $state<'none' | 'loading' | 'ok' | 'missing' | 'failed'>('none');
  let oneReload = $state(0);
  /** Why the note on screen could not be read again. */
  let stale = $state('');

  /** What the person is doing on the right: reading, editing, or writing a new note. */
  let mode = $state<'read' | 'edit' | 'new'>('read');
  let draftBody = $state('');
  let draftTags = $state('');
  let busy = $state(false);
  let said = $state('');
  let problem = $state('');
  /** Why the draft in the editor is not saved; stays until a save works or the draft is left. */
  let unsaved = $state('');
  /** The text and tags the editor started from: what a save is compared with. */
  let base = $state<{ body: string; tags: string[] } | null>(null);
  /** Counts the drafts started: a save that answers late touches only its own. */
  let draftNo = 0;
  /** The tags a new note's editor started with. */
  let newTags = '';
  let linking = $state(false);
  /** The tick line being made into a ticket (FT-866), with the subject being typed. */
  let making = $state<{ note: string; line: number; raw: string; subject: string } | null>(null);

  // the list: asked again a moment after the last keystroke
  $effect(() => {
    const q = { who, tag, q: query, archived };
    void reload;
    const asked = JSON.stringify(q);
    const ctl = new AbortController();
    const t = setTimeout(
      async () => {
        try {
          list = await getNotes(q, ctl.signal);
          listFor = asked;
          listFailed = false;
        } catch {
          // a 401 already sent the person to sign-in (api.ts); a cancel is not a failure
          // a failed re-read of what is on screen leaves it there
          if (!ctl.signal.aborted && asked !== listFor) listFailed = true;
        }
      },
      query ? 250 : 0,
    );
    return () => {
      clearTimeout(t);
      ctl.abort();
    };
  });

  // the open note
  $effect(() => {
    const id = route.id;
    void oneReload;
    if (!id) {
      one = null;
      oneState = 'none';
      return;
    }
    // untracked: the answer below sets `one`, which must not ask again
    if (untrack(() => one?.id) !== id) oneState = 'loading';
    const ctl = new AbortController();
    void getNote(id, ctl.signal).then(
      (n) => {
        one = n;
        oneState = 'ok';
        stale = '';
      },
      (e: unknown) => {
        if (ctl.signal.aborted) return;
        const gone = e instanceof ApiFailure && e.status === 404;
        const onScreen = one?.id === id;
        // a re-read never takes a held draft off the screen, not even for a deleted note
        if (gone && !(onScreen && dirty)) oneState = 'missing';
        else if (onScreen) {
          oneState = 'ok';
          stale = gone ? 'This note no longer exists on the server. Copy any text you want to keep.' : 'This note could not be read again just now.';
        } else oneState = 'failed';
      },
    );
    return () => ctl.abort();
  });

  // someone else may have written or changed a note: read the list and the open
  // note again on a live change and when the tab comes back. Only `list` and
  // `one` are read anew, never the draft; an editor whose note moved shows both
  // texts (changedElsewhere).
  let listSoon: ReturnType<typeof setTimeout> | undefined;
  function reread() {
    // one read of the list for a burst of changes
    clearTimeout(listSoon);
    listSoon = setTimeout(() => (reload += 1), 800);
    // a save on its way reads it again itself
    if (!busy && route.id) oneReload += 1;
  }
  let seenSeq = status.lastSeq;
  $effect(() => {
    const seq = status.lastSeq;
    if (seq === seenSeq) return;
    seenSeq = seq;
    untrack(reread);
  });

  // a different note opened: leave the editor and the messages behind; a draft
  // held over a sign-in goes back into its editor (FT-1803)
  let shownId: string | null | undefined;
  $effect(() => {
    const id = route.id;
    if (id === shownId) return;
    shownId = id;
    if (mode === 'edit') mode = 'read';
    linking = false;
    said = '';
    problem = '';
    unsaved = '';
    stale = '';
    const held = mode === 'new' ? null : takeDraft(id);
    if (!held) return;
    mode = id ? 'edit' : 'new';
    draftNo += 1;
    draftBody = held.body;
    draftTags = held.tags;
    newTags = held.newTags;
    base = held.base;
  });

  const sameTags = (a: string[], b: string[]) => JSON.stringify(a) === JSON.stringify(b);

  /** Something is typed that no save has kept. */
  const dirty = $derived(
    mode === 'new'
      ? draftBody.trim() !== '' || draftTags !== newTags
      : mode === 'edit' && base !== null && (draftBody !== base.body || !sameTags(tagsOf(draftTags), base.tags)),
  );

  // any way out of the screen (the router asks: Back, Search, the palette) and
  // closing or reloading the tab (and the top bar's "?") ask first
  $effect(() => {
    if (!dirty) return;
    // read again when asked: the draft may just have been given up
    const onLeave = (e: BeforeUnloadEvent) => {
      if (dirty) e.preventDefault();
    };
    addEventListener('beforeunload', onLeave);
    const unguard = guardLeave(mayDrop);
    return () => {
      removeEventListener('beforeunload', onLeave);
      unguard();
    };
  });

  // a session that ends takes this screen away without asking: put the draft aside
  $effect(() =>
    beforeSignedOut(() => {
      if (dirty) holdDraft({ id: mode === 'new' ? null : route.id, body: draftBody, tags: draftTags, newTags, base: $state.snapshot(base) });
    }),
  );

  /** May the editor be left? Asks when that would lose something typed. */
  function mayDrop(): boolean {
    if (!dirty) return true;
    if (!confirm('Discard what you typed? It is not saved.')) return false;
    mode = 'read';
    return true;
  }

  /** A link that leaves the draft (another note, a menu entry) asks before it is followed. */
  function guardLinks(e: MouseEvent) {
    if (!dirty || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    const a = e.target instanceof Element ? e.target.closest<HTMLAnchorElement>('a[href]') : null;
    if (!a || a.target === '_blank' || a.origin !== location.origin) return;
    // the note being edited, opened again, loses nothing
    if (mode === 'edit' && a.pathname + a.search === location.pathname + location.search) return;
    if (!mayDrop()) {
      e.preventDefault();
      e.stopPropagation();
    }
  }

  // the Link to search reads the copy of the index on this device
  $effect(() => {
    if (linking) void openIndex().then(() => syncIndex());
  });
  const items = $derived.by(() => {
    void localIndex.version;
    return linking ? allItems().filter((i) => i.id !== one?.id) : [];
  });

  let heading1: HTMLHeadingElement | undefined = $state();
  onMount(() => {
    heading1?.focus();
    return () => clearTimeout(listSoon);
  });

  const pinned = $derived(list?.notes.filter((n) => n.pinned) ?? []);
  const recent = $derived(list?.notes.filter((n) => !n.pinned) ?? []);

  const emptyWhy = $derived.by(() => {
    if (query.trim() || tag) return 'Nothing matches. Try other words or another tag.';
    if (archived) return 'No archived notes.';
    if (who === 'mine') return 'You have not written a note yet. New note starts one.';
    if (who === 'agents') return 'No agent has written a note yet.';
    if (who === 'for_me') return 'No agent has written a note for you yet.';
    return 'There are no notes yet. New note starts one; agents can write notes for you too.';
  });

  function open(e: MouseEvent, id: string) {
    mode = mode === 'new' ? 'read' : mode;
    linkClick(e, 'notes', null, id);
  }

  function refresh() {
    reload += 1;
    oneReload += 1;
  }

  /** Run one change; a refusal or a lost connection is said in plain words. */
  async function act(what: () => Promise<void>, done: string): Promise<boolean> {
    busy = true;
    said = '';
    problem = '';
    try {
      await what();
      said = done;
      refresh();
      return true;
    } catch (e) {
      // with no answer there is nothing new to read, and a re-read would fail too
      if (e instanceof ApiFailure) refresh();
      problem =
        e instanceof ApiFailure && e.code === 'conflict'
          ? 'This note was changed somewhere else. Nothing was saved. It is shown again as it is now.'
          : failText(e);
      return false;
    } finally {
      busy = false;
    }
  }

  function startNew() {
    if (!mayDrop()) return;
    mode = 'new';
    draftNo += 1;
    draftBody = '';
    draftTags = tag;
    newTags = tag;
    said = '';
    problem = '';
    unsaved = '';
    if (route.id) navigate('notes');
  }

  async function saveNew() {
    const body = draftBody.trim();
    if (!body) {
      problem = 'Write something first.';
      return;
    }
    const mine = draftNo;
    const sent = { body: draftBody, tags: tagsOf(draftTags) };
    const sentTags = draftTags;
    let made = '';
    const ok = await act(async () => {
      made = await createNote(sent.body, sent.tags, null);
    }, 'Saved.');
    // left, or another draft begun, while the answer was on its way: not ours to touch
    if (draftNo !== mine || mode !== 'new') return;
    if (!ok || !made) return keepUnsaved();
    const more = draftBody !== sent.body || draftTags !== sentTags;
    mode = 'read';
    unsaved = '';
    // the draft goes on as an edit of the made note, so opening it keeps the editor
    if (more) shownId = made;
    navigate('notes', null, made);
    if (more) {
      mode = 'edit';
      base = sent;
      said = SAVED_SOME;
    }
  }

  const SAVED_SOME = 'Saved. What you typed since is not saved yet.';

  function startEdit(n: Note) {
    mode = 'edit';
    draftNo += 1;
    draftBody = n.body;
    draftTags = n.tags.join(', ');
    base = { body: n.body, tags: [...n.tags] };
    said = '';
    problem = '';
    unsaved = '';
  }

  /** A failed save's words stay by the editor. */
  function keepUnsaved() {
    // left while the save was on its way: the words stay where they show
    if (mode === 'read') return;
    unsaved = problem;
    problem = '';
  }

  /** The note is no longer what the editor started from: a save would write over the other change. */
  const changedElsewhere = (n: Note) => base !== null && (n.body !== base.body || !sameTags(n.tags, base.tags));

  /** After a change elsewhere: keep the draft (the next Save replaces the other), or take the other. */
  function resolve(n: Note, keep: 'mine' | 'theirs') {
    base = { body: n.body, tags: [...n.tags] };
    if (keep === 'theirs') {
      draftBody = n.body;
      draftTags = n.tags.join(', ');
    }
    unsaved = '';
  }

  async function saveEdit(n: Note) {
    if (!base || changedElsewhere(n)) return;
    if (!draftBody.trim()) {
      problem = 'A note cannot be empty. Archive it instead.';
      return;
    }
    const set: Record<string, unknown> = {};
    if (draftBody !== base.body) set.body = draftBody;
    const tags = tagsOf(draftTags);
    const unset: string[] = [];
    if (!sameTags(tags, base.tags)) {
      if (tags.length > 0) set.tags = tags;
      else unset.push('tags');
    }
    if (Object.keys(set).length === 0 && unset.length === 0) {
      mode = 'read';
      return;
    }
    const mine = draftNo;
    const sent = { body: draftBody, tags };
    const sentTags = draftTags;
    const ok = await act(() => updateNote(n.id, n.v, set, unset), 'Saved.');
    // another note, or another draft, is on screen by now: not ours to touch
    if (draftNo !== mine || route.id !== n.id) return;
    if (!ok) return keepUnsaved();
    unsaved = '';
    if (draftBody === sent.body && draftTags === sentTags) mode = 'read';
    else if (mode === 'edit') {
      // typed since Save: the editor stays, now compared with what was saved
      base = sent;
      if (one?.v === n.v) one = { ...n, ...sent };
      said = SAVED_SOME;
    }
  }

  async function tick(n: Note, line: number, box: HTMLInputElement) {
    const before = !box.checked;
    if (!(await act(() => updateNote(n.id, n.v, { body: flipTick(n.body, line) }), ''))) box.checked = before;
  }

  function startTicket(note: string, line: number, raw: string, text: string) {
    making = { note, line, raw, subject: text.trim().slice(0, 200) };
    said = '';
    problem = '';
  }

  async function saveTicket(n: Note) {
    // a half-made ticket belongs to the note it was started on
    if (!making || making.note !== n.id) return;
    const subject = making.subject.trim();
    if (!subject) {
      problem = 'A ticket needs a subject.';
      return;
    }
    const raw = making.raw;
    let made = '';
    const ok = await act(async () => {
      made = await makeTicket(n.id, subject, raw);
    }, '');
    if (ok) {
      making = null;
      said = `Made ${made}. Your note is unchanged.`;
    }
  }

  function setFlag(n: Note, name: 'pinned' | 'archived', on: boolean) {
    const words = name === 'pinned' ? (on ? 'Pinned.' : 'Unpinned.') : on ? 'Archived. It is kept, only hidden from the list.' : 'Back in the list.';
    void act(() => updateNote(n.id, n.v, { [name]: on }), words);
  }

  function linkTo(n: Note, it: IndexItem) {
    linking = false;
    if (n.about.some((a) => a.id === it.id)) return;
    void act(() => linkAbout(n.id, it.id), `Linked to ${it.id}.`);
  }

  function unlink(link: string, id: string) {
    void act(() => unlinkAbout(link), `No longer linked to ${id}.`);
  }

  let fileBox = $state<HTMLInputElement | null>(null);
  async function addPhotos(n: Note, files: FileList | null) {
    if (!files || files.length === 0) return;
    const picked = [...files].map(pick);
    busy = true;
    said = 'Sending…';
    problem = '';
    const added = await addAll(n.id, picked, 'on a note');
    busy = false;
    said = added > 0 ? `${added === 1 ? 'Photo' : `${added} files`} added.` : '';
    const failed = picked.filter((p) => p.state === 'failed');
    if (failed.length > 0) problem = `${failed[0]!.file.name}: ${failed[0]!.error}`;
    if (fileBox) fileBox.value = '';
    refresh();
  }

  const IMAGE = /^image\/(png|jpeg|gif|webp)$/;
</script>

<svelte:window onclickcapture={guardLinks} />
<svelte:document onvisibilitychange={() => document.visibilityState === 'visible' && reread()} />

{#snippet who_chip(n: NoteRow)}
  <span class="by" class:agent={!n.mine}>{byWords(n)}</span>
  {#if !n.mine && n.for === 'flynn'}<span class="for">for you</span>{/if}
{/snippet}

{#snippet row(n: NoteRow)}
  <li>
    <a class="row" class:on={route.id === n.id} href={hrefFor('notes', null, n.id)} onclick={(e) => open(e, n.id)} aria-current={route.id === n.id ? 'true' : undefined}>
      <span class="rtitle">
        {#if n.pinned}<span class="pin" aria-label="Pinned">📌</span>{/if}
        {heading(n)}
      </span>
      {#if n.preview}<span class="preview">{plainPreview(n.preview)}</span>{/if}
      <span class="meta">
        {@render who_chip(n)}
        <span>{whenWords(n.updated_ms)}</span>
        {#if n.ticks.all > 0}<span>{n.ticks.done}/{n.ticks.all} ticked</span>{/if}
        {#if n.photos > 0}<span>{n.photos} {n.photos === 1 ? 'photo' : 'photos'}</span>{/if}
        {#each n.about.slice(0, 2) as a (a.link)}<span class="ref">{a.id}</span>{/each}
      </span>
    </a>
  </li>
{/snippet}

<div class="notes" class:opened={!!route.id || mode === 'new'}>
  <section class="list" aria-labelledby="notes-h">
    <div class="head">
      <h1 id="notes-h" bind:this={heading1} tabindex="-1">Notes</h1>
      <button class="btn btn-primary" type="button" onclick={startNew}>New note</button>
    </div>
    <form class="filters" role="search" onsubmit={(e) => e.preventDefault()}>
      <label class="field">
        <span class="sr">Search notes</span>
        <input type="search" bind:value={query} maxlength="100" autocomplete="off" placeholder="Search notes" />
      </label>
      <div class="chips" role="group" aria-label="Whose notes">
        {#each WHO_CHIPS as c (c.value)}
          <button type="button" class="chip" aria-pressed={who === c.value} onclick={() => (who = c.value)}>{c.label}</button>
        {/each}
        <button type="button" class="chip" aria-pressed={archived} onclick={() => (archived = !archived)}>Archived</button>
      </div>
      {#if list && list.tags.length > 0}
        <div class="chips" role="group" aria-label="Tags">
          {#each list.tags as t (t.tag)}
            <button type="button" class="chip tag" aria-pressed={tag === t.tag} onclick={() => (tag = tag === t.tag ? '' : t.tag)}>#{t.tag} <span class="n">{t.count}</span></button>
          {/each}
        </div>
      {/if}
    </form>

    {#if listFailed}
      <p class="problem" role="alert">The notes could not be loaded. Check the connection and try again.</p>
    {:else if list === null}
      <p class="dim" role="status">Loading notes.</p>
    {:else if list.notes.length === 0}
      <section class="empty"><p>{emptyWhy}</p></section>
    {:else}
      {#if pinned.length > 0}
        <h2 class="group">Pinned</h2>
        <ul class="rows">
          {#each pinned as n (n.id)}{@render row(n)}{/each}
        </ul>
      {/if}
      {#if recent.length > 0}
        <h2 class="group">Recent</h2>
        <ul class="rows">
          {#each recent as n (n.id)}{@render row(n)}{/each}
        </ul>
      {/if}
      {#if list.truncated}<p class="dim">Only the newest {list.count} are shown. Search or pick a tag to see others.</p>{/if}
    {/if}
  </section>

  <section class="pane" aria-label="The open note">
    {#if mode === 'new'}
      <button class="back btn btn-quiet" type="button" onclick={() => mayDrop() && (mode = 'read')}>Back to the list</button>
      <h2 class="ntitle">New note</h2>
      <p class="dim">The first line is its title. Start a line with <code>- [ ]</code> for a tick box.</p>
      <label class="field">
        <span>Note</span>
        <!-- the person just pressed New note to write one: the cursor goes in the box -->
        <textarea bind:value={draftBody} rows="10" maxlength="65536" {@attach (el) => el.focus()}></textarea>
      </label>
      <label class="field">
        <span>Tags, with commas between</span>
        <input type="text" bind:value={draftTags} maxlength="400" autocomplete="off" />
      </label>
      <div class="actions">
        <button class="btn btn-primary" type="button" disabled={busy} onclick={saveNew}>Save</button>
        <button class="btn btn-quiet" type="button" disabled={busy} onclick={() => (mode = 'read')}>Cancel</button>
      </div>
      {#if unsaved}<p class="problem" role="alert">{unsaved}</p>{/if}
      {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
    {:else if !route.id}
      <p class="dim hint">Pick a note to read it here, or start a new one.</p>
    {:else}
      <a class="back" href={hrefFor('notes')} onclick={(e) => linkClick(e, 'notes')}>All notes</a>
      {#if oneState === 'loading'}
        <p class="dim" role="status">Loading.</p>
      {:else if oneState === 'missing'}
        <h2 class="ntitle">Not found</h2>
        <p class="dim">There is no note {route.id}.</p>
      {:else if oneState === 'failed' || !one}
        <p class="problem" role="alert">This note could not be loaded.</p>
      {:else}
        {@const n = one}
        <header class="nhead">
          <h2 class="ntitle">{heading(n)}</h2>
          <div class="tools">
            <button class="btn" type="button" aria-pressed={n.pinned} disabled={busy} onclick={() => setFlag(n, 'pinned', !n.pinned)}>{n.pinned ? 'Unpin' : 'Pin'}</button>
            <button class="btn" type="button" disabled={busy} onclick={() => (linking = !linking)} aria-expanded={linking}>Link to…</button>
          </div>
        </header>
        <p class="nmeta">
          {@render who_chip(n)}
          <span>{n.id} · changed {whenWords(n.updated_ms)} · {n.versions} {n.versions === 1 ? 'version' : 'versions'}</span>
          {#each n.tags as t (t)}<span class="tagchip">#{t}</span>{/each}
          {#if n.archived}<span class="tagchip">Archived</span>{/if}
        </p>
        {#if !n.mine}
          <p class="agentnote">Written by the agent {n.author}{n.for === 'flynn' ? ' for you' : ''}. These are not your words.</p>
        {/if}

        <div class="about" aria-label="What this note is about">
          <span class="dim">About</span>
          {#each n.about as a (a.link)}
            <span class="aboutchip">
              <a href={a.id.startsWith('NT-') ? hrefFor('notes', null, a.id) : itemHref(a.id)} onclick={(e) => (a.id.startsWith('NT-') ? open(e, a.id) : openItem(e, a.id))}>{a.id}{a.title ? ` ${a.title}` : ''}</a>
              <button type="button" class="x" aria-label={`Unlink ${a.id}`} disabled={busy} onclick={() => unlink(a.link, a.id)}>×</button>
            </span>
          {:else}
            <span class="dim">nothing yet</span>
          {/each}
        </div>
        {#if linking}
          <div class="linker">
            <ItemSearch {items} label="Link this note to a ticket, page, asset or device" focus onpick={(it) => linkTo(n, it)} />
            <button class="btn btn-quiet" type="button" onclick={() => (linking = false)}>Cancel</button>
          </div>
        {/if}

        {#if mode === 'edit'}
          <label class="field">
            <span>Note</span>
            <textarea bind:value={draftBody} rows="14" maxlength="65536"></textarea>
          </label>
          <label class="field">
            <span>Tags, with commas between</span>
            <input type="text" bind:value={draftTags} maxlength="400" autocomplete="off" />
          </label>
          {#if changedElsewhere(n)}
            <section class="theirs" aria-labelledby="theirs-h">
              <h3 id="theirs-h">The note as it is now</h3>
              <pre>{n.body}</pre>
              <p class="dim">Tags: {n.tags.join(', ') || 'none'}</p>
              <p>Yours is in the box above. Keep mine, then Save, writes it over this one.</p>
              <div class="actions">
                <button class="btn" type="button" disabled={busy} onclick={() => resolve(n, 'mine')}>Keep mine</button>
                <button class="btn" type="button" disabled={busy} onclick={() => resolve(n, 'theirs')}>Keep theirs</button>
              </div>
            </section>
          {/if}
          <div class="actions">
            <button class="btn btn-primary" type="button" disabled={busy || changedElsewhere(n)} onclick={() => saveEdit(n)}>Save</button>
            <button class="btn btn-quiet" type="button" disabled={busy} onclick={() => ((mode = 'read'), (unsaved = ''))}>Cancel</button>
          </div>
          {#if unsaved}<p class="problem" role="alert">{unsaved}</p>{/if}
        {:else}
          <div class="body" class:agentbody={!n.mine}>
            {#each pieces(n.body) as p, i (i)}
              {#if p.t === 'md'}
                <Markdown source={p.text} />
              {:else}
                {@const made = sparkedFor(n.sparked, p.raw)}
                <div class="tickline">
                  <label class="tick" class:done={p.done}>
                    <input type="checkbox" checked={p.done} disabled={busy} onchange={(e) => tick(n, p.line, e.currentTarget)} />
                    <span>{p.text}</span>
                  </label>
                  {#if made}
                    <a class="made" href={itemHref(made.id)} onclick={(e) => openItem(e, made.id)} title={made.title ?? undefined} data-testid="made">→ {made.id}</a>
                  {:else if !(making?.note === n.id && making.line === p.line)}
                    <button class="btn btn-quiet mk" type="button" disabled={busy} onclick={() => startTicket(n.id, p.line, p.raw, p.text)} aria-label={`Make a ticket from: ${p.text}`}>Make ticket</button>
                  {/if}
                </div>
                {#if making?.note === n.id && making.line === p.line}
                  <div class="maker" data-testid="maker">
                    <label class="field">
                      <span>New ticket from this line</span>
                      <input type="text" bind:value={making.subject} maxlength="200" autocomplete="off" />
                    </label>
                    <div class="actions">
                      <button class="btn btn-primary" type="button" disabled={busy} onclick={() => saveTicket(n)}>Create ticket</button>
                      <button class="btn btn-quiet" type="button" disabled={busy} onclick={() => (making = null)}>Cancel</button>
                    </div>
                  </div>
                {/if}
              {/if}
            {/each}
          </div>
        {/if}

        {@const loose = (n.sparked ?? []).filter((s) => !pieces(n.body).some((p) => p.t === 'tick' && sparkedFor([s], p.raw)))}
        {#if loose.length > 0}
          <section class="sparked" aria-labelledby="sparked-h">
            <h3 id="sparked-h">Tickets made from this note</h3>
            <ul>
              {#each loose as s (s.link)}
                <li>
                  <a href={itemHref(s.id)} onclick={(e) => openItem(e, s.id)}>{s.id}{s.title ? ` ${s.title}` : ''}</a>
                  {#if s.quote}<span class="dim">from “{s.quote.trim()}”</span>{/if}
                </li>
              {/each}
            </ul>
          </section>
        {/if}

        {#if n.attachments.length > 0}
          <div class="files">
            {#each n.attachments as f (f.link)}
              {#if f.forgotten}
                <span class="file">{f.filename}. {forgottenText(f.forgotten.at)}</span>
              {:else if f.inline && IMAGE.test(f.mime)}
                <a href={`/api/v1/blob/${f.hash}`} target="_blank" rel="noopener"><img src={`/api/v1/blob/${f.hash}`} alt={f.caption ?? f.filename} loading="lazy" /></a>
              {:else}
                <a class="file" href={`/api/v1/blob/${f.hash}`} target="_blank" rel="noopener">{f.filename}</a>
              {/if}
            {/each}
          </div>
        {/if}

        {#if n.notes_about.length > 0}
          <section class="others" aria-labelledby="others-h">
            <h3 id="others-h">Notes on this{n.mine ? ' (your text above is never changed by them)' : ''}</h3>
            <ul>
              {#each n.notes_about as o (o.id)}
                <li>
                  {@render who_chip(o)}
                  <a href={hrefFor('notes', null, o.id)} onclick={(e) => open(e, o.id)}>{heading(o)}</a>
                  <span class="dim">· {whenWords(o.updated_ms)}</span>
                </li>
              {/each}
            </ul>
          </section>
        {/if}

        {#if mode !== 'edit'}
          <div class="actions">
            <button class="btn" type="button" disabled={busy} onclick={() => startEdit(n)}>Edit</button>
            <label class="btn filebtn">
              Add photo
              <input bind:this={fileBox} type="file" accept="image/*" multiple disabled={busy} onchange={(e) => addPhotos(n, e.currentTarget.files)} />
            </label>
            <button class="btn btn-quiet" type="button" disabled={busy} onclick={() => setFlag(n, 'archived', !n.archived)}>{n.archived ? 'Unarchive' : 'Archive'}</button>
          </div>
        {/if}
        {#if stale}<p class="problem" role="status">{stale}</p>{/if}
        {#if said}<p class="said" role="status">{said}</p>{/if}
        {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
      {/if}
    {/if}
  </section>
</div>

<style>
  .notes {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--sp-4);
  }

  /* a computer: the list at the left, the open note at the right (mockup 1) */
  @media (min-width: 900px) {
    .notes {
      grid-template-columns: minmax(18rem, 24rem) minmax(0, 1fr);
      align-items: start;
    }
    .pane {
      position: sticky;
      top: var(--sp-4);
    }
    .back {
      display: none !important;
    }
  }

  /* a phone: the list, or one note full screen (mockup 3) */
  @media (max-width: 899.98px) {
    .notes.opened .list {
      display: none;
    }
    .notes:not(.opened) .pane {
      display: none;
    }
  }

  .list,
  .pane {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    min-width: 0;
  }

  .pane {
    padding: var(--sp-4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
  }

  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-3);
  }

  h1:focus {
    outline: none;
  }

  .dim {
    color: var(--text-dim);
  }

  .hint {
    margin: var(--sp-5) 0;
    text-align: center;
  }

  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }

  .filters {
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

  input[type='search'],
  input[type='text'],
  textarea {
    min-height: 44px;
    font-size: 16px;
    padding: var(--sp-2) var(--sp-3);
    color: var(--text);
    background: var(--ink-2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    font-family: inherit;
  }

  textarea {
    resize: vertical;
    line-height: 1.5;
  }

  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .chip {
    min-height: 44px;
    padding: 0 var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: 999px;
    background: transparent;
    color: var(--text-dim);
    font-size: var(--fs-s);
    cursor: pointer;
  }

  .chip[aria-pressed='true'] {
    border-color: var(--live);
    color: var(--live);
    background: var(--live-soft);
  }

  .chip .n {
    color: var(--text-faint);
  }

  .group {
    margin: var(--sp-2) 0 0;
    font-size: var(--fs-s);
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-dim);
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

  .rows li + li {
    border-top: 1px solid var(--line);
  }

  .row {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-height: 56px;
    padding: var(--sp-3) var(--sp-4);
    color: var(--text);
    border-inline-start: 3px solid transparent;
  }

  .row:hover {
    background: var(--ink-3);
  }

  .row.on {
    background: var(--ink-3);
    border-inline-start-color: var(--live);
  }

  .rtitle {
    font-weight: 650;
    overflow-wrap: anywhere;
  }

  .pin {
    margin-inline-end: var(--sp-1);
  }

  .preview {
    color: var(--text-dim);
    font-size: var(--fs-s);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .meta,
  .nmeta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
    margin: 0;
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  .by {
    padding: 1px var(--sp-2);
    border: 1px solid var(--up);
    border-radius: 999px;
    color: var(--up);
  }

  .by.agent {
    border-color: var(--doing);
    color: var(--doing);
  }

  .for {
    color: var(--doing);
  }

  .ref,
  .tagchip {
    padding: 1px var(--sp-2);
    border: 1px solid var(--line-strong);
    border-radius: 999px;
    font-family: var(--font-mono);
  }

  .back {
    display: inline-flex;
    align-items: center;
    align-self: flex-start;
    min-height: 44px;
    color: var(--live);
  }

  .nhead {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--sp-3);
  }

  .ntitle {
    margin: 0;
    font-size: var(--fs-xl, 1.5rem);
    overflow-wrap: anywhere;
  }

  .tools,
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .btn[aria-pressed='true'] {
    border-color: var(--needs);
    color: var(--needs);
  }

  .agentnote {
    margin: 0;
    padding: var(--sp-2) var(--sp-3);
    border: 1px dashed var(--doing);
    border-radius: var(--radius-s);
    color: var(--doing);
    font-size: var(--fs-s);
  }

  .about {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-2) var(--sp-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
    background: var(--ink-3);
  }

  .aboutchip {
    display: inline-flex;
    align-items: center;
    border: 1px solid var(--line-strong);
    border-radius: 999px;
    overflow: hidden;
  }

  .aboutchip a {
    display: inline-flex;
    align-items: center;
    min-height: 44px;
    padding: 0 var(--sp-3);
    color: var(--live);
    font-size: var(--fs-s);
  }

  .x {
    min-width: 44px;
    min-height: 44px;
    border: 0;
    border-inline-start: 1px solid var(--line);
    background: transparent;
    color: var(--text-dim);
    cursor: pointer;
  }

  .linker {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .body {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    overflow-wrap: anywhere;
  }

  .agentbody {
    padding-inline-start: var(--sp-3);
    border-inline-start: 3px solid var(--doing);
  }

  .tick {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 44px;
    cursor: pointer;
  }

  .tick input {
    width: 22px;
    height: 22px;
    accent-color: var(--up);
  }

  .tickline {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    flex-wrap: wrap;
  }

  .tickline .tick {
    flex: 1 1 12rem;
  }

  .mk {
    min-height: 44px;
    font-size: var(--fs-s);
  }

  .made {
    display: inline-flex;
    align-items: center;
    min-height: 44px;
    padding-inline: var(--sp-2);
    font-family: var(--font-mono);
    font-size: var(--fs-s);
    color: var(--live);
  }

  .maker {
    display: grid;
    gap: var(--sp-2);
    padding: var(--sp-3);
    margin-block: var(--sp-2);
    border: 1px dashed var(--line);
    border-radius: var(--radius, 8px);
  }

  .sparked ul {
    margin: 0;
    padding-inline-start: var(--sp-4);
  }

  .tick.done span {
    color: var(--text-dim);
    text-decoration: line-through;
  }

  .files {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .files img {
    display: block;
    max-width: min(100%, 22rem);
    max-height: 18rem;
    border-radius: var(--radius-s);
    border: 1px solid var(--line);
  }

  .file {
    display: inline-flex;
    align-items: center;
    min-height: 44px;
    color: var(--live);
  }

  .others {
    padding: var(--sp-3);
    border: 1px dashed var(--doing);
    border-radius: var(--radius-s);
  }

  .others h3 {
    margin: 0 0 var(--sp-2);
    font-size: var(--fs-s);
    color: var(--doing);
  }

  .others ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .others a {
    color: var(--text);
  }

  .filebtn {
    position: relative;
    display: inline-flex;
    align-items: center;
    cursor: pointer;
  }

  .filebtn input {
    position: absolute;
    inset: 0;
    opacity: 0;
    cursor: pointer;
  }

  .empty {
    border: 1px dashed var(--line-strong);
    border-radius: var(--radius);
    padding: var(--sp-5);
    color: var(--text-dim);
  }

  .theirs {
    padding: var(--sp-3);
    border: 1px dashed var(--down);
    border-radius: var(--radius-s);
  }

  .theirs h3 {
    margin: 0;
    font-size: var(--fs-s);
  }

  .theirs pre {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font-family: inherit;
  }

  .said {
    margin: 0;
    color: var(--up);
  }

  .problem {
    margin: 0;
    color: var(--down);
  }
</style>
