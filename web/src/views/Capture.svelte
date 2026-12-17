<script lang="ts">
  // Capture: one box, one press. It never asks for a kind; Claude files it
  // later. The capture is put on this device first and then sent, so with no
  // connection it waits here ("waiting to send") and goes, in order and with
  // its own key, when the server is back (captureQueue.svelte.ts).
  import { onMount } from 'svelte';
  import { registerActions } from '../lib/actions.svelte';
  import { MAX_CAPTURE_NOTE, MAX_SUBJECT } from '../lib/captureKeys.svelte';
  import { discard, edit, flush, openQueue, queue, refused, submit, waiting } from '../lib/captureQueue.svelte';
  import Toolbar from '../lib/Toolbar.svelte';

  let input: HTMLInputElement | undefined = $state();
  let text = $state('');
  let busy = $state(false);
  let say = $state<{ tone: 'ok' | 'bad'; words: string } | null>(null);
  // set while a kept note is being changed (FT-864): it goes back as a note
  let as = $state<'note' | undefined>(undefined);

  const max = $derived(as === 'note' ? MAX_CAPTURE_NOTE : MAX_SUBJECT);
  const tooLong = $derived(text.trim().length > max);
  const wait = $derived(waiting());
  const kept = $derived(refused());

  onMount(() => {
    void openQueue();
    input?.focus();
    return registerActions([
      {
        id: 'capture.file',
        label: 'Capture it',
        touch: 'button',
        run: file,
      },
      {
        id: 'capture.send-now',
        label: 'Send now',
        touch: 'button',
        run: () => flush(),
        // only while something is waiting
        enabled: () => waiting().length > 0,
      },
    ]);
  });

  async function file() {
    const t = text.trim();
    if (busy) return;
    if (!t) {
      say = { tone: 'bad', words: 'Type something to capture first.' };
      input?.focus();
      return;
    }
    if (t.length > max) return;
    const kind = as;
    busy = true;
    say = null;
    // the box is empty from the press, so the next thought can be typed while this one goes
    text = '';
    try {
      const r = await submit(t, kind);
      as = undefined;
      if (r.kind === 'sent') {
        say = {
          tone: 'ok',
          words: r.replayed
            ? 'Already captured.'
            : kind === 'note'
              ? `Saved${r.id ? ` as ${r.id}` : ''}. It is a note on Notes.`
              : `Captured${r.id ? ` as ${r.id}` : ''}. It is an idea ticket in the inbox.`,
        };
      } else if (r.kind === 'queued') {
        say = {
          tone: 'ok',
          words: 'Saved on this device. It is waiting to send, and goes when the server is back.',
        };
      } else {
        say = { tone: 'bad', words: `${r.why} It is kept below, to change or throw away.` };
      }
    } finally {
      busy = false;
      input?.focus();
    }
  }

  async function change(n: number) {
    const was = queue.items.find((i) => i.n === n)?.as;
    const back = await edit(n);
    if (back === null) return;
    as = was;
    text = back;
    say = null;
    input?.focus();
  }

  const trouble = $derived(
    queue.trouble === 'offline'
      ? 'The server cannot be reached. Trying again soon, and when the connection is back.'
      : queue.trouble === 'server'
        ? 'The server is not answering properly. Trying again soon.'
        : queue.trouble === 'signed_out'
          ? 'You are signed out. These go when you sign in again.'
          : null,
  );
</script>

<div class="page">
  <h1>Capture</h1>

  <form
    class="box"
    onsubmit={(e) => {
      e.preventDefault();
      void file();
    }}
  >
    <label class="field">
      <span class="sr-only">Capture a thought</span>
      <input
        bind:this={input}
        bind:value={text}
        type="text"
        placeholder="Capture a thought"
        autocomplete="off"
        autocapitalize="sentences"
        enterkeyhint="send"
      />
    </label>
    {#if as === 'note'}<p class="as">Changing a note: it goes back as a note.</p>{/if}
    {#if text.length >= max - 20}<p class="count" class:bad={text.length >= max} data-testid="subject-count" aria-live="polite">{text.length}/{max}</p>{/if}
    {#if tooLong}<p class="bad">Too long: {max} characters at most.</p>{/if}
    <Toolbar label="Capture actions" ids={['capture.file', 'capture.send-now']} primary={['capture.file']} {busy} />
  </form>

  <div class="msg" role="status" aria-live="polite">
    {#if say && say.tone === 'ok'}{say.words}{/if}
  </div>
  {#if say && say.tone === 'bad'}<p class="bad" role="alert">{say.words}</p>{/if}

  {#if wait.length}
    <section aria-labelledby="h-wait">
      <h2 id="h-wait">Waiting to send ({wait.length})</h2>
      {#if trouble}<p class="hint" role="status">{trouble}</p>{/if}
      {#if !queue.durable}
        <p class="bad" role="status">This device cannot keep them across a reload. Do not close this page until they are sent.</p>
      {/if}
      <ol class="rows" data-capture-waiting>
        {#each wait as e (e.n)}
          <li>
            <span class="text">{e.text}</span>
            {#if e.as === 'note'}<span class="as">note</span>{/if}
          </li>
        {/each}
      </ol>
    </section>
  {/if}

  {#if kept.length}
    <section aria-labelledby="h-kept">
      <h2 id="h-kept">Refused ({kept.length})</h2>
      <ul class="rows" data-capture-refused>
        {#each kept as e (e.n)}
          <li>
            <div class="what">
              <span class="text">{e.text}</span>
              {#if e.as === 'note'}<span class="as">note</span>{/if}
              <span class="bad">{e.why}</span>
            </div>
            <button class="btn" type="button" aria-label={`Edit: ${e.text}`} onclick={() => void change(e.n)}>Edit</button>
            <button class="btn btn-quiet" type="button" aria-label={`Discard: ${e.text}`} onclick={() => void discard(e.n)}>
              Discard
            </button>
          </li>
        {/each}
      </ul>
    </section>
  {/if}
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    max-width: 70ch;
  }

  .box {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }

  input {
    width: 100%;
    min-height: 44px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-2);
    /* 16px so iOS does not zoom on focus */
    font-size: 16px;
  }

  input::placeholder {
    color: var(--text-dim);
  }

  .msg:empty {
    display: none;
  }

  .hint {
    margin: 0;
    color: var(--text-dim);
  }

  .bad {
    margin: 0;
    color: var(--down);
  }

  section {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
  }

  .rows li {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-2) var(--sp-4);
    min-height: 52px;
  }

  .rows li + li {
    border-top: 1px solid var(--line);
  }

  .what {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-width: 0;
  }

  .as {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .text {
    flex: 1;
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }
  .count {
    margin: 0;
    text-align: right;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }
</style>
