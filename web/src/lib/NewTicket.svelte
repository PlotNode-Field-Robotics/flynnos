<script lang="ts">
  // Quick create on the Tickets list (FT-542): a subject (required), a kind
  // (task unless changed), and optionally a category (one already in use on
  // this device) and a priority. Sent as
  // one create through the command route (plan, then apply that plan); on
  // success the new ticket's page opens.
  import Sheet from './Sheet.svelte';
  import { explain } from './bulk';
  import { MAX_SUBJECT } from './captureKeys.svelte';
  import { NEW_KINDS, PRIORITIES, createTicket } from './tickets';

  let {
    open,
    categories,
    labels = new Map(),
    onclose,
    oncreated,
  }: {
    open: boolean;
    categories: string[];
    /** The words for a category code (FT-655: labels, not codes); a code with none shows as itself. */
    labels?: ReadonlyMap<string, string>;
    onclose: () => void;
    oncreated: (id: string) => void;
  } = $props();

  let subject = $state('');
  let kind = $state('task');
  let category = $state('');
  let priority = $state('');
  let busy = $state(false);
  let error = $state('');

  const ready = $derived(subject.trim() !== '' && subject.trim().length <= MAX_SUBJECT && !busy);

  // a fresh form each time it opens
  $effect(() => {
    if (!open) return;
    subject = '';
    kind = 'task';
    category = '';
    priority = '';
    error = '';
    busy = false;
  });

  async function save() {
    if (!ready) return;
    busy = true;
    error = '';
    try {
      const id = await createTicket({ subject, kind, category, priority });
      oncreated(id);
    } catch (e) {
      error = explain(e);
    } finally {
      busy = false;
    }
  }
</script>

<Sheet {open} title="New ticket" {onclose}>
  <form
    class="form"
    data-new-ticket
    onsubmit={(e) => {
      e.preventDefault();
      void save();
    }}
  >
    <label class="field">
      <span>Subject</span>
      <input type="text" bind:value={subject} required autocomplete="off" autocapitalize="sentences" />
      {#if subject.length >= MAX_SUBJECT - 20}<span class="count" class:over={subject.length >= MAX_SUBJECT} data-testid="subject-count" aria-live="polite">{subject.length}/{MAX_SUBJECT}</span>{/if}
    </label>
    <div class="row">
      <label class="field">
        <span>Kind</span>
        <select bind:value={kind}>
          {#each NEW_KINDS as k (k)}
            <option value={k}>{k}</option>
          {/each}
        </select>
      </label>
      <label class="field">
        <span>Priority</span>
        <select bind:value={priority}>
          <option value="">Not set</option>
          {#each PRIORITIES as p (p)}
            <option value={p}>{p}</option>
          {/each}
        </select>
      </label>
    </div>
    <label class="field">
      <span>Category</span>
      <select bind:value={category}>
        <option value="">Not set</option>
        {#each categories as c (c)}
          <option value={c}>{labels.get(c) ?? c}</option>
        {/each}
      </select>
    </label>
    {#if error}<p class="bad" role="alert" data-new-ticket-error>{error}</p>{/if}
    <div class="acts">
      <button class="btn btn-primary" type="submit" disabled={!ready}>{busy ? 'Creating' : 'Create'}</button>
    </div>
  </form>
</Sheet>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-3);
  }

  .row .field {
    flex: 1 1 8rem;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    font-size: var(--fs-s);
    color: var(--text-dim);
    min-width: 0;
  }

  select,
  input {
    min-height: 44px;
    font-size: 16px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-3);
    color: var(--text);
    min-width: 0;
  }

  .acts {
    display: flex;
    justify-content: flex-end;
  }

  .acts .btn {
    min-height: 44px;
  }

  .bad {
    margin: 0;
    color: var(--down);
  }
  .count.over {
    color: var(--down);
  }

  .count {
    text-align: right;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }
</style>
