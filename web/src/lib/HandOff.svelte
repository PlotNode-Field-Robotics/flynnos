<script module lang="ts">
  // The keys of tries that may have gone through (a lost answer, a server
  // error), by item and note. They outlive the box, so the same note sent
  // again cannot be handed over twice (FT-1524).
  const uncertain: Record<string, string> = {};
</script>

<script lang="ts">
  // Hand to Claude (the drop box): a note about this item, for the next agent.
  // Dictation is the phone keyboard's own mic, so this is one plain textarea.
  // It posts to the capture-scoped route, so it has the rights of Capture and
  // no more. The server files it as an idea under this item; the next brief
  // lists it as waiting.
  import { untrack } from 'svelte';
  import { ApiFailure, confirmed, postJson } from './api';

  // bytes, as the server counts them (a wide script uses more per character)
  const MAX_NOTE = 3000;
  // `opened`: start with the note box open (the ticket page's ⋯ menu asked for it)
  let { id, opened = false }: { id: string; opened?: boolean } = $props();

  let open = $state(untrack(() => opened));
  let text = $state('');
  let phase = $state<'idle' | 'sending' | 'done' | 'failed'>('idle');
  let why = $state('');
  let replayed = $state(false);

  const note = $derived(text.trim());
  const tooLong = $derived(new TextEncoder().encode(note).length > MAX_NOTE);

  // typing again after a finished or failed try starts a new one
  function typed() {
    if (phase === 'done' || phase === 'failed') phase = 'idle';
  }

  async function send(e: SubmitEvent) {
    e.preventDefault();
    if (!note || tooLong || phase === 'sending') return;
    const sent = `${id}\n${note}`;
    // the same note reuses its uncertain try's key; a changed note gets a new one
    const key = uncertain[sent] ?? `portal-hand-${crypto.randomUUID()}`;
    phase = 'sending';
    try {
      const r = await confirmed(postJson<{ replayed?: boolean }>('/handoff', { about: id, note, idempotency_key: key }));
      delete uncertain[sent];
      replayed = r.replayed === true;
      text = '';
      phase = 'done';
    } catch (err) {
      // a plain refusal wrote nothing; a lost answer, a server error, 408 and 429 may have
      if (err instanceof ApiFailure && err.status !== 408 && err.status !== 429) {
        // signed out says nothing of an earlier try: its key is kept
        if (err.status !== 401) delete uncertain[sent];
        why =
          err.status === 401
            ? 'You are signed out.'
            : err.status === 422
              ? 'This item cannot take a hand-off (it may be closed, or not a ticket).'
              : `The server refused it (${err.code}).`;
      } else {
        uncertain[sent] = key;
        why = 'It may not have been sent. Trying again is safe: it cannot be handed over twice.';
      }
      phase = 'failed';
    }
  }
</script>

<section aria-labelledby="h-hand" data-testid="handoff">
  <h2 id="h-hand">Hand to Claude</h2>
  {#if phase === 'done'}
    <p role="status" class="ok" data-testid="handoff-done">
      {replayed ? 'Already handed over.' : 'Handed over.'} It shows as waiting for the agent in the next brief.
    </p>
  {/if}
  {#if !open}
    <button class="btn" type="button" data-testid="handoff-open" onclick={() => (open = true)}>Hand to Claude</button>
  {:else}
    <form onsubmit={send}>
      <label for="hand-note">Note for Claude about {id}</label>
      <textarea
        id="hand-note"
        bind:value={text}
        oninput={typed}
        rows="4"
        autocomplete="off"
        autocapitalize="sentences"
        placeholder="What should Claude do or look at? Dictate with the keyboard mic."
      ></textarea>
      {#if tooLong}<p class="bad">Too long: {MAX_NOTE} bytes at most (about {MAX_NOTE} letters).</p>{/if}
      {#if phase === 'failed'}<p role="alert" class="bad">{why}</p>{/if}
      <div class="row">
        <button class="btn btn-primary" type="submit" disabled={!note || tooLong || phase === 'sending'}>
          {phase === 'sending' ? 'Sending' : phase === 'failed' ? 'Try again' : 'Send'}
        </button>
        <button class="btn btn-quiet" type="button" onclick={() => (open = false)}>Close</button>
      </div>
    </form>
  {/if}
</section>

<style>
  section {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  form {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  label {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  textarea {
    width: 100%;
    box-sizing: border-box;
    min-height: 96px;
    padding: var(--sp-2) var(--sp-3);
    font: inherit;
    color: inherit;
    background: var(--ink-2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    resize: vertical;
  }

  .row {
    display: flex;
    gap: var(--sp-2);
  }

  .btn {
    align-self: flex-start;
    min-height: 44px;
  }

  .ok {
    margin: 0;
  }

  .bad {
    margin: 0;
    color: var(--down);
  }
</style>
