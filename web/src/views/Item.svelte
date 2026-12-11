<script lang="ts">
  // The item page, at a permanent address (/i/FT-21). Read only: it shows one
  // item as the server sends it (fields as text, never as HTML), who made it
  // and from what kind of source (F-065.2: a quiet mark, no banners), the
  // connected items and the history. Nothing is drawn that the server did not
  // send, so a field nobody set is simply not there (RL-16). A Codex article
  // (CDX-n) is read in the article reader (lib/Article.svelte) instead of the
  // plain field list.
  import { ApiFailure } from '../lib/api';
  import Article from '../lib/Article.svelte';
  import Empty from '../lib/Empty.svelte';
  import HandOff from '../lib/HandOff.svelte';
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
  import { hrefFor, itemHref, linkClick, openItem, route } from '../lib/router.svelte';
  import { status } from '../lib/status.svelte';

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
  // the title is the heading; the other fields are the body
  const body = $derived(item ? item.fields.filter((f) => f.name !== 'title' && fieldText(f) !== '') : []);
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
</script>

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
        {#if item.closed}<span class="chip">closed</span>{/if}
        <span class="prov" data-prov={item.provenance.prov} title={PROV[item.provenance.prov].means} data-testid="item-prov">
          Made by {PROV[item.provenance.prov].word}{item.provenance.prov === 'flynn' ? '' : `, ${item.provenance.by}`}
        </span>
      </div>
      <h1>{heading}</h1>
      <p class="hint">
        Created {when.format(new Date(item.created))}. Updated {when.format(new Date(item.updated))}. Version
        <span class="mono">{item.v}</span>.
      </p>
    </header>

    {#if item.article}
      <!-- a Codex article reads as an article: a reading column, files, claims, versions -->
      <Article article={item.article} />
    {:else if body.length}
      <section aria-labelledby="h-fields">
        <h2 id="h-fields">Details</h2>
        <dl>
          {#each body as f (f.name)}
            <div>
              <dt>{f.name}</dt>
              <dd data-field={f.name} data-prov={f.prov ?? undefined}>
                {#if guessKind(f) === 'guess'}<span class="guess" data-testid="ai-guess" title="An AI guess: an agent wrote this. Not confirmed yet.">{fieldText(f)}</span>{:else if guessKind(f) === 'unknown'}<span class="guess" data-testid="unknown-source" title="Who wrote this is not known. Not confirmed.">{fieldText(f)}</span>{:else}{fieldText(f)}{/if}
              </dd>
            </div>
          {/each}
        </dl>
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
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  dd {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .rows,
  .history {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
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
