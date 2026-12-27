<script lang="ts">
  // Bulk edit for the rows picked on the Views screen: choose a field (the
  // closed lists the registry gives the kind, so nothing here names a field),
  // choose a value, then PREVIEW. The preview is the server's own dry run
  // (the command route's plan): it lists each item and what changes, and
  // writes nothing. Only "Apply" commits that plan, as one change with one
  // receipt, and the receipt can be taken back with Undo.
  import { Unconfirmed } from './api';
  import { apply, editable, explain, MAX_BULK, plan, PlanGone, setOp, undo, type Plan } from './bulk';
  import type { IndexItem } from './localIndex.svelte';
  import type { KindDef } from './registry';
  import { needsItsPage, statusMove, statusOps, statusWord } from './tickets';
  import Sheet from './Sheet.svelte';

  interface Props {
    /** The picked rows. */
    items: readonly IndexItem[];
    /** Their kind, or null when the picked rows are of different kinds. */
    kind: KindDef | null;
    /** Called after anything was written (an apply or an undo): refresh what is shown. */
    onchanged: () => void | Promise<void>;
    onclear: () => void;
  }
  let { items, kind, onchanged, onclear }: Props = $props();

  const fields = $derived((kind?.fields ?? []).filter((f) => f.type === 'select' && (f.options?.length ?? 0) > 0));
  let field = $state('');
  let value = $state('');
  let phase = $state<'idle' | 'planning' | 'preview' | 'applying' | 'undoing'>('idle');
  let pending = $state<Plan | null>(null);
  /** What the pending plan was asked to do, as it was then: the picks and rows may move under an open preview. */
  let asked = $state({ field: '', value: '', count: 0, closing: 0, reopening: 0, recut: 0, questions: [] as string[] });
  /** A write's rows are still being read again: the picks hold old status and versions until then. */
  let refreshing = $state(false);
  let skipped = $state(0);
  let error = $state('');
  let done = $state<{ receipt: string; count: number; undone: boolean } | null>(null);

  const fieldDef = $derived(fields.find((f) => f.name === field) ?? null);
  const options = $derived(fieldDef?.options ?? []);
  // an item that already has the value would make the whole plan refuse ("changes nothing"), so it is left out
  const noVersion = $derived(items.filter((i) => !editable(i)));
  // open questions a status cannot be set on from here (FT-1940): named, never sent
  const questions = $derived(field === 'status' && value !== '' ? items.filter((i) => editable(i) && needsItsPage(i, value)) : []);
  const targets = $derived(items.filter((i) => editable(i) && !(field === 'status' && (i.status === value || needsItsPage(i, value)))));
  const tickets = (n: number) => `${n} ${n === 1 ? 'ticket' : 'tickets'}`;
  const reason = $derived(`bulk edit from Views: set ${field} to ${value}`);

  function pickField(name: string) {
    field = name;
    value = '';
    error = '';
  }

  async function preview() {
    if (!fieldDef || value === '' || targets.length === 0 || refreshing) return;
    phase = 'planning';
    error = '';
    done = null;
    const moves = field === 'status' ? targets.map((i) => statusMove(i, value)) : [];
    const n = (m: string) => moves.filter((x) => x === m).length;
    const now = { field, value, count: targets.length, closing: n('close'), reopening: n('reopen'), recut: n('recut'), questions: questions.map((i) => i.id) };
    const ops = targets.flatMap((i) => (field === 'status' ? statusOps(i, value) : [setOp(i, field, value)]));
    // a change between Done and Canceled takes two ops
    if (ops.length > MAX_BULK) {
      error = `That is ${ops.length} changes, over the ${MAX_BULK} one plan takes. Pick fewer rows. Nothing was written.`;
      phase = 'idle';
      return;
    }
    try {
      pending = await plan(ops, reason);
      asked = now;
      skipped = items.length - noVersion.length - questions.length - targets.length;
      phase = 'preview';
    } catch (e) {
      error = explain(e);
      phase = 'idle';
    }
  }

  async function confirm() {
    if (!pending) return;
    phase = 'applying';
    try {
      const receipt = await apply(pending.planId, reason);
      done = { receipt, count: asked.count, undone: false };
      error = '';
      pending = null;
      phase = 'idle';
      onclear();
      await reread();
    } catch (e) {
      error = explain(e);
      // not known whether it was written: the preview stays, and confirming again sends the same apply
      if (e instanceof Unconfirmed && !(e instanceof PlanGone)) {
        phase = 'preview';
        return;
      }
      pending = null;
      phase = 'idle';
    }
  }

  async function reread() {
    refreshing = true;
    try {
      await onchanged();
    } finally {
      refreshing = false;
    }
  }

  function cancel() {
    pending = null;
    phase = 'idle';
  }

  async function takeBack() {
    if (!done || done.undone) return;
    phase = 'undoing';
    try {
      await undo(done.receipt);
      done = { ...done, undone: true };
      error = '';
      await reread();
    } catch (e) {
      error = explain(e);
    }
    phase = 'idle';
  }

  const busy = $derived(phase !== 'idle' && phase !== 'preview');
</script>

{#if items.length > 0}
  <div class="bar" role="group" aria-label="Edit the picked rows" data-bulk>
    <strong class="n" data-bulk-count>{items.length} picked</strong>
    {#if !kind}
      <span class="note">Pick rows of one kind to edit them together.</span>
    {:else if fields.length === 0}
      <span class="note">This kind has no list-valued field to set in bulk.</span>
    {:else if items.length > MAX_BULK}
      <span class="note">Pick at most {MAX_BULK} rows at a time.</span>
    {:else}
      <label class="field">
        <span>Field</span>
        <select value={field} onchange={(e) => pickField(e.currentTarget.value)}>
          <option value="">Choose</option>
          {#each fields as f (f.name)}
            <option value={f.name}>{f.name}</option>
          {/each}
        </select>
      </label>
      <label class="field">
        <span>Set to</span>
        <select bind:value disabled={!fieldDef}>
          <option value="">Choose</option>
          {#each options as o (o)}
            <option value={o}>{o}</option>
          {/each}
        </select>
      </label>
      {#if noVersion.length > 0}
        <span class="note" data-bulk-noversion>Can't edit (no version): {noVersion.map((i) => i.id).join(', ')}</span>
      {/if}
      {#if questions.length > 0}
        <span class="note" data-bulk-questions>Left out (answer or drop each question on its own page): {questions.map((i) => i.id).join(', ')}</span>
      {/if}
      {#if refreshing}<span class="note" role="status" data-bulk-refreshing>Reading the rows again</span>{/if}
      <button class="btn" type="button" disabled={!fieldDef || value === '' || targets.length === 0 || busy || refreshing} onclick={() => void preview()}>
        Preview changes
      </button>
    {/if}
    <button class="btn" type="button" onclick={onclear} disabled={busy}>Clear picks</button>
  </div>
{/if}

{#if error}
  <p class="msg bad" role="alert" data-bulk-error>{error}</p>
{/if}
{#if done}
  <p class="msg" role="status" data-bulk-done>
    {#if done.undone}
      Undone ({done.receipt}).
    {:else}
      Applied to {done.count} {done.count === 1 ? 'item' : 'items'} as one change ({done.receipt}).
      <button class="btn" type="button" disabled={busy} onclick={() => void takeBack()}>Undo</button>
    {/if}
  </p>
{/if}

<Sheet open={phase === 'preview' || phase === 'applying'} title="Preview of the change" onclose={cancel}>
  {#if pending}
    <p class="sum" data-bulk-summary>
      {#if asked.closing || asked.reopening || asked.recut}
        {#if asked.closing}Close {tickets(asked.closing)} as {statusWord(asked.value)}.{/if}
        {#if asked.reopening}Reopen {tickets(asked.reopening)} as {statusWord(asked.value)}.{/if}
        {#if asked.recut}Change {tickets(asked.recut)} already closed to {statusWord(asked.value)}.{/if}
        {#if asked.count > asked.closing + asked.reopening + asked.recut}Set status to {statusWord(asked.value)} on {tickets(asked.count - asked.closing - asked.reopening - asked.recut)}.{/if}
      {:else}
        Set {asked.field} to {asked.value} on {asked.count}
        {asked.count === 1 ? 'item' : 'items'}.
      {/if}
      Nothing is written until you apply.
    </p>
    {#if asked.questions.length > 0}<p class="note">Left out, a question with no answer: {asked.questions.join(', ')}.</p>{/if}
    {#if skipped > 0}<p class="note">{skipped} already {skipped === 1 ? 'has' : 'have'} this value and {skipped === 1 ? 'is' : 'are'} left out.</p>{/if}
    <ul class="rows" aria-label="What changes">
      {#each pending.rows as r, i (i)}
        <li data-preview-row={r.id}>
          <span class="rid">{r.id}</span>
          {#each r.changes as c (c.field)}
            <span class="chg">{c.field}: {c.from} → {c.to}</span>
          {/each}
        </li>
      {/each}
    </ul>
    {#each pending.warnings as w (w)}
      <p class="msg" role="status">{w}</p>
    {/each}
    {#if error}<p class="msg bad" role="alert" data-bulk-unknown>{error}</p>{/if}
    <div class="actions">
      <button class="btn btn-primary" type="button" disabled={phase === 'applying'} onclick={() => void confirm()}>
        Apply to {asked.count} {asked.count === 1 ? 'item' : 'items'}
      </button>
      <button class="btn" type="button" disabled={phase === 'applying'} onclick={cancel}>Cancel</button>
    </div>
  {/if}
</Sheet>

<style>
  .bar {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: var(--sp-3);
    padding: var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
    background: var(--ink-2);
  }

  .n {
    align-self: center;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  select {
    min-height: 44px;
    font-size: 16px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-3);
    color: var(--text);
  }

  .note,
  .msg {
    margin: 0;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .msg {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-3);
  }

  .bad {
    color: var(--down);
  }

  .rows {
    list-style: none;
    margin: var(--sp-3) 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    max-height: 40dvh;
    overflow: auto;
  }

  .rows li {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2) var(--sp-3);
  }

  .rid {
    font-family: var(--font-mono);
    color: var(--text-dim);
  }

  .actions {
    display: flex;
    gap: var(--sp-3);
    flex-wrap: wrap;
  }

  .sum {
    margin: 0;
  }
</style>
