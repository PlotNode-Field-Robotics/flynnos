<script lang="ts">
  // The edit view of a Codex article (Codex C9, FT-1036; build brief FT-1027):
  //
  // - the title, why it is kept, and the text, Markdown with a live preview
  //   beside it on a wide box (below it on a narrow one), pictures included;
  // - the claims as rows: what is claimed, its mark, its source and what it
  //   applies to; add, remove, move up and down. Each claim keeps the id the
  //   server gave it; a new one is numbered by the server when it is saved;
  // - one save: one update of only the changed fields, pinned to the version
  //   the edit started from (plan, then apply). When someone else saved a
  //   newer version meanwhile, the server says no and nothing is written:
  //   fields only they changed are taken in, and each field both changed is
  //   shown side by side, yours and theirs, to keep one or the other.
  //
  // A field the page cannot show exactly as stored (a hidden record id in it)
  // is shown read only and never sent back, so nothing is lost by a save.
  import { untrack } from 'svelte';
  import Markdown from './Markdown.svelte';
  import { filesByName, findPicture, hexOf, type Pictures } from './codex';
  import { getItem, MARK, type ClaimMark, type ItemResponse } from './item';
  import { failText, isConflict, saveOp as save } from './ticketEdit';
  import { changed, draftOf, EDIT_FIELDS, LABEL, LIMITS, newClaim, problems, rebase, same, saveOp, take, type Draft, type DraftClaim, type EditField } from './articleEdit';

  let {
    item,
    onclose,
    onsaved,
  }: {
    /** The item page's answer; it may be refreshed while the edit is open. */
    item: ItemResponse;
    /** Leave the edit view with nothing saved. */
    onclose: () => void;
    /** A save went through: the page reads the article again. */
    onsaved: () => void;
  } = $props();

  // the version the edit started from, and what it held: the save is pinned to it
  const first = untrack(() => ({ v: item.v, draft: draftOf(item)! }));
  let baseV = $state(first.v);
  let base = $state<Draft>(structuredClone(first.draft));
  let draft = $state<Draft>(structuredClone(first.draft));

  // what may be written back: from the version the save is pinned to, never
  // from a newer page refresh (that version's fields are not in the draft yet)
  let exact = $state(new Set(untrack(() => item.article?.exact ?? [])));
  const editable = (f: EditField) => exact.has(f);

  const dirty = $derived(changed(base, draft));
  const wrong = $derived(problems(draft));
  const blocked = $derived(Object.keys(wrong).some((k) => editable(k.split('.')[0] as EditField)));

  type Phase = { s: 'idle' } | { s: 'saving' } | { s: 'failed'; text: string };
  let phase = $state<Phase>({ s: 'idle' });
  /** Fields both sides changed, waiting for Flynn to keep one. */
  let conflicts = $state<EditField[]>([]);
  /** Their version, while conflicts wait. */
  let theirs = $state<{ v: string; by: string; draft: Draft } | null>(null);
  /** Fields taken in from the newer version without asking (only they changed them). */
  let taken = $state<EditField[]>([]);
  let discarding = $state(false);

  /** Someone saved a newer version while this edit was open (the page refreshed). */
  const newer = $derived(item.v !== baseV && conflicts.length === 0);

  const files = $derived(item.article?.files ?? []);
  const byName = $derived(filesByName(files));
  const pictures: Pictures = {
    find: (file) => {
      const f = findPicture(byName, file);
      const hex = f ? hexOf(f.blob) : null;
      return f && hex ? { hex, name: f.name } : null;
    },
    open: () => {},
  };

  const MARKS = Object.keys(MARK) as ClaimMark[];

  /** Read the newest version and sort it into the draft. */
  async function catchUp(): Promise<boolean> {
    let fresh: ItemResponse;
    try {
      fresh = await getItem(item.id);
    } catch {
      phase = { s: 'failed', text: 'The article changed since you opened it, and the new version could not be read. Nothing was saved. Try again.' };
      return false;
    }
    const now = draftOf(fresh);
    if (!now) return false;
    // a field the newer version holds as not shown in full is never sent:
    // it takes their value as shown (and never saves it), and a change of
    // mine to it cannot be kept
    const nowExact = new Set(fresh.article?.exact ?? []);
    const lost = EDIT_FIELDS.filter((f) => !nowExact.has(f) && !same(base, draft, f));
    const r = rebase(base, draft, now);
    for (const f of EDIT_FIELDS) if (!nowExact.has(f)) take(r.draft, now, f);
    exact = nowExact;
    draft = r.draft;
    taken = r.taken.filter((f) => nowExact.has(f));
    conflicts = r.conflicts.filter((f) => nowExact.has(f));
    if (lost.length) {
      phase = {
        s: 'failed',
        text: `Your change to ${lost.map((f) => LABEL[f].toLowerCase()).join(', ')} could not be kept: the newer version holds something the Portal does not show in full. Nothing was saved. Ask Claude to change it.`,
      };
    }
    theirs = r.conflicts.length ? { v: fresh.v, by: fresh.provenance.by, draft: now } : null;
    base = structuredClone(now);
    baseV = fresh.v;
    return true;
  }

  async function onSave() {
    if (phase.s === 'saving' || blocked || conflicts.length) return;
    const op = saveOp(item.id, baseV, base, draft);
    if (!op) return onclose();
    // only fields shown exactly as stored are ever sent
    for (const f of ['set', 'unset'] as const) {
      const part = op[f];
      if (part && (Array.isArray(part) ? part : Object.keys(part)).some((n: string) => !editable(n as EditField))) {
        phase = { s: 'failed', text: 'A field changed that the Portal cannot save as shown. Nothing was saved.' };
        return;
      }
    }
    phase = { s: 'saving' };
    try {
      await save(op, 'edited in the Codex editor');
      phase = { s: 'idle' };
      onsaved();
    } catch (e) {
      if (isConflict(e)) {
        phase = { s: 'idle' };
        if (!(await catchUp())) return;
        if (!conflicts.length && phase.s === 'idle') phase = { s: 'failed', text: 'Someone saved a newer version while you edited. Their changes to other fields are in now; nothing of yours was lost. Look, then save again.' };
      } else {
        phase = { s: 'failed', text: failText(e) };
      }
    }
  }

  /** Keep my value of a field both changed, or theirs. */
  function settle(f: EditField, keep: 'mine' | 'theirs') {
    if (keep === 'theirs' && theirs) take(draft, theirs.draft, f);
    conflicts = conflicts.filter((x) => x !== f);
    if (!conflicts.length) theirs = null;
  }

  function onCancel() {
    if (dirty.length && !discarding) {
      discarding = true;
      return;
    }
    onclose();
  }

  function move(i: number, by: number) {
    const j = i + by;
    if (j < 0 || j >= draft.claims.length) return;
    const list = [...draft.claims];
    [list[i], list[j]] = [list[j]!, list[i]!];
    draft.claims = list;
  }

  const claimLine = (c: DraftClaim) => `${c.id ?? 'new'} · ${MARK[c.mark].word} · ${c.text}`;
</script>

<section class="edit" data-testid="article-edit" aria-labelledby="edit-h">
  <header class="ehead">
    <h1 id="edit-h">Editing <span class="mono">{item.id}</span></h1>
    <div class="do">
      <button class="btn btn-quiet" type="button" data-testid="edit-cancel" onclick={onCancel}>{discarding ? 'Press again to throw away your changes' : 'Cancel'}</button>
      <button class="btn btn-primary" type="button" data-testid="edit-save" disabled={phase.s === 'saving' || blocked || conflicts.length > 0} onclick={() => void onSave()}
        >{phase.s === 'saving' ? 'Saving…' : dirty.length ? 'Save' : 'Done'}</button
      >
    </div>
  </header>
  <p class="hint">
    Started from version {baseV.replace('v:', '')}.
    {#if dirty.length}Changed: {dirty.map((f) => LABEL[f]).join(', ')}.{:else}No changes yet.{/if}
  </p>

  {#if newer}
    <p class="banner" role="status" data-testid="edit-newer">Someone saved a newer version while you were editing. Saving will bring their changes in and ask you about any field you both changed.</p>
  {/if}
  {#if taken.length && !conflicts.length}
    <p class="banner" role="status" data-testid="edit-taken">Taken in from the newer version: {taken.map((f) => LABEL[f]).join(', ')}.</p>
  {/if}
  {#if phase.s === 'failed'}
    <p class="banner bad" role="alert" data-testid="edit-failed">{phase.text}</p>
  {/if}

  {#if conflicts.length && theirs}
    <section class="conflicts" data-testid="edit-conflicts" aria-labelledby="cf-h">
      <h2 id="cf-h">Changed by you and by {theirs.by}</h2>
      <p class="hint">Version {theirs.v.replace('v:', '')} was saved while you edited. Nothing was written. For each field, keep yours or take theirs, then save.</p>
      {#each conflicts as f (f)}
        <div class="cf" data-testid="conflict" data-field={f}>
          <h3>{LABEL[f]}</h3>
          <div class="sides">
            <div class="side">
              <p class="who">Yours</p>
              {#if f === 'claims'}
                <ol class="cl">{#each draft.claims as c, i (i)}<li>{claimLine(c)}</li>{/each}</ol>
              {:else}
                <pre>{draft[f] || '(empty)'}</pre>
              {/if}
              <button class="btn" type="button" onclick={() => settle(f, 'mine')}>Keep mine</button>
            </div>
            <div class="side">
              <p class="who">Theirs</p>
              {#if f === 'claims'}
                <ol class="cl">{#each theirs.draft.claims as c, i (i)}<li>{claimLine(c)}</li>{/each}</ol>
              {:else}
                <pre>{theirs.draft[f] || '(empty)'}</pre>
              {/if}
              <button class="btn" type="button" onclick={() => settle(f, 'theirs')}>Take theirs</button>
            </div>
          </div>
        </div>
      {/each}
    </section>
  {/if}

  {#snippet locked(f: EditField)}
    <p class="locked" data-testid="locked" data-field={f}>
      The Portal cannot save this as shown: it holds something the page does not show in full (a record it does not name, or a field this article does not have). Ask Claude to change it.
    </p>
  {/snippet}

  <label class="field">
    <span class="lbl">Title</span>
    <input type="text" bind:value={draft.title} disabled={!editable('title')} maxlength={LIMITS.title * 2} data-testid="edit-title" aria-invalid={!!wrong.title} />
    {#if !editable('title')}{@render locked('title')}{/if}
    {#if wrong.title}<span class="err">{wrong.title}</span>{/if}
  </label>

  <label class="field">
    <span class="lbl">Why it is kept</span>
    <input type="text" bind:value={draft.why} disabled={!editable('why')} data-testid="edit-why" aria-invalid={!!wrong.why} />
    {#if !editable('why')}{@render locked('why')}{/if}
    {#if wrong.why}<span class="err">{wrong.why}</span>{/if}
  </label>

  <div class="field">
    <span class="lbl" id="body-l">Text <span class="hint">Markdown. Pictures: <span class="mono">![caption](file:name.jpg)</span></span></span>
    {#if editable('body')}
      <div class="split">
        <textarea bind:value={draft.body} aria-labelledby="body-l" data-testid="edit-body" spellcheck="true" aria-invalid={!!wrong.body}></textarea>
        <div class="preview" data-testid="edit-preview" aria-label="Preview">
          {#if draft.body.trim()}<Markdown source={draft.body} wide {pictures} />{:else}<p class="quiet">The preview shows here as you type.</p>{/if}
        </div>
      </div>
    {:else}
      {@render locked('body')}
    {/if}
    {#if wrong.body}<span class="err">{wrong.body}</span>{/if}
  </div>

  <section class="field" aria-labelledby="claims-l">
    <h2 class="lbl" id="claims-l">Claims <span class="c">{draft.claims.length}</span></h2>
    {#if editable('claims')}
      <ol class="claims">
        {#each draft.claims as c, i (i)}
          <li class="claim" data-testid="edit-claim" data-id={c.id ?? 'new'}>
            <div class="row1">
              <span class="cid mono" title="Claim id">{c.id ?? 'new'}</span>
              <select bind:value={c.mark} aria-label={`Mark of claim ${i + 1}`} data-testid="edit-claim-mark">
                {#each MARKS as m (m)}<option value={m}>{MARK[m].word}</option>{/each}
              </select>
              <span class="grow"></span>
              <button class="btn btn-quiet" type="button" aria-label={`Move claim ${i + 1} up`} disabled={i === 0} onclick={() => move(i, -1)}>Up</button>
              <button class="btn btn-quiet" type="button" aria-label={`Move claim ${i + 1} down`} disabled={i === draft.claims.length - 1} onclick={() => move(i, 1)}>Down</button>
              <button class="btn btn-quiet" type="button" aria-label={`Remove claim ${i + 1}`} onclick={() => (draft.claims = draft.claims.filter((_, j) => j !== i))}>Remove</button>
            </div>
            <textarea class="ctext" bind:value={c.text} rows="2" aria-label={`What claim ${i + 1} says`} data-testid="edit-claim-text" aria-invalid={!!wrong[`claims.${i}.text`]}></textarea>
            {#if wrong[`claims.${i}.text`]}<span class="err">{wrong[`claims.${i}.text`]}</span>{/if}
            <input type="text" bind:value={c.source} placeholder="Source: manual p. 42, FT-88, a web address" aria-label={`Source of claim ${i + 1}`} data-testid="edit-claim-source" />
            {#if wrong[`claims.${i}.source`]}<span class="err">{wrong[`claims.${i}.source`]}</span>{/if}
            <div class="applies">
              <input type="text" bind:value={c.model} placeholder="Model" aria-label={`Model claim ${i + 1} applies to`} />
              <input type="text" bind:value={c.hw_rev} placeholder="Revision" aria-label={`Revision claim ${i + 1} applies to`} />
              <input type="text" bind:value={c.firmware} placeholder="Firmware" aria-label={`Firmware claim ${i + 1} applies to`} />
            </div>
            {#each ['model', 'hw_rev', 'firmware'] as k (k)}{#if wrong[`claims.${i}.${k}`]}<span class="err">{wrong[`claims.${i}.${k}`]}</span>{/if}{/each}
          </li>
        {/each}
      </ol>
      {#if wrong.claims}<span class="err">{wrong.claims}</span>{/if}
      <button class="btn" type="button" data-testid="edit-add-claim" disabled={draft.claims.length >= LIMITS.claims} onclick={() => (draft.claims = [...draft.claims, newClaim()])}>Add a claim</button>
    {:else}
      {@render locked('claims')}
    {/if}
  </section>

  <div class="do foot">
    <button class="btn btn-quiet" type="button" onclick={onCancel}>{discarding ? 'Press again to throw away your changes' : 'Cancel'}</button>
    <button class="btn btn-primary" type="button" disabled={phase.s === 'saving' || blocked || conflicts.length > 0} onclick={() => void onSave()}>{phase.s === 'saving' ? 'Saving…' : dirty.length ? 'Save' : 'Done'}</button>
  </div>
  <p class="hint">Notes, tags and files are changed through Claude for now.</p>
</section>

<style>
  .edit {
    max-width: 80rem;
  }

  .ehead {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
    align-items: center;
    justify-content: space-between;
  }

  h1 {
    margin: var(--sp-2) 0 var(--sp-1);
    font-size: 1.5rem;
  }

  .do {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .foot {
    justify-content: flex-end;
    margin-top: var(--sp-4);
  }

  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .quiet {
    color: var(--text-faint);
  }

  .banner {
    margin: var(--sp-2) 0;
    padding: var(--sp-2) var(--sp-3);
    background: var(--needs-soft);
    border-left: 3px solid var(--needs);
    border-radius: var(--radius-s);
    font-size: var(--fs-s);
  }

  .banner.bad {
    background: var(--down-soft);
    border-left-color: var(--down);
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    margin: var(--sp-4) 0 0;
  }

  .lbl {
    margin: 0;
    font-size: var(--fs-s);
    font-weight: 600;
    color: var(--text);
  }

  .c {
    color: var(--text-faint);
    font-weight: 400;
  }

  input,
  textarea,
  select {
    font: inherit;
    color: var(--text);
    background: var(--ink-2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    padding: var(--sp-2);
  }

  input:disabled {
    color: var(--text-dim);
  }

  .split {
    display: grid;
    grid-template-columns: 1fr;
    gap: var(--sp-3);
  }

  .split textarea {
    min-height: 24rem;
    font-family: ui-monospace, 'SF Mono', Menlo, Consolas, monospace;
    font-size: var(--fs-s);
    line-height: 1.5;
    resize: vertical;
  }

  .preview {
    min-height: 8rem;
    max-height: 70vh;
    overflow: auto;
    padding: var(--sp-2) var(--sp-3);
    background: var(--page);
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
  }

  @media (min-width: 1100px) {
    .split {
      grid-template-columns: 1fr 1fr;
    }

    .split textarea {
      min-height: 70vh;
    }
  }

  .err {
    color: var(--down);
    font-size: var(--fs-s);
  }

  .locked {
    margin: 0;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .claims {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .claim {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    padding: var(--sp-2) var(--sp-3);
    background: var(--ink-2);
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
  }

  .row1 {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
    align-items: center;
  }

  .grow {
    flex: 1;
  }

  .cid {
    color: var(--text-faint);
    font-size: var(--fs-xs);
    min-width: 2.5rem;
  }

  .ctext {
    resize: vertical;
  }

  .applies {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: var(--sp-1);
  }

  .conflicts {
    margin: var(--sp-3) 0;
    padding: var(--sp-3);
    border: 1px solid var(--needs);
    border-radius: var(--radius-s);
  }

  .conflicts h2 {
    margin: 0;
    font-size: 1.1rem;
  }

  .cf h3 {
    margin: var(--sp-3) 0 var(--sp-1);
    font-size: var(--fs-s);
  }

  .sides {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(16rem, 1fr));
    gap: var(--sp-2);
  }

  .side {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    align-items: flex-start;
    min-width: 0;
  }

  .who {
    margin: 0;
    font-size: var(--fs-xs);
    color: var(--text-dim);
    text-transform: uppercase;
    letter-spacing: 0.06em;
  }

  .side pre,
  .cl {
    width: 100%;
    max-height: 20rem;
    overflow: auto;
    margin: 0;
    padding: var(--sp-2);
    background: var(--ink-2);
    border-radius: var(--radius-s);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font-size: var(--fs-s);
  }

  .cl {
    padding-left: 1.6rem;
  }
</style>
