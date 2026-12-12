<script lang="ts">
  // The Capture dialog (FT-541 audit): the + at the top right opens it in the
  // middle of the screen over a dimmed Portal, like the command palette. A text
  // box, then the choices from the registry (capture.svelte.ts); Save files the
  // text with the chosen target. A native <dialog>: focus stays inside, Escape
  // and the backdrop close it. What waited or was refused stays on the Capture
  // page (/capture), which this dialog links to.
  import { tick } from 'svelte';
  import { CAPTURE_TARGETS, capturing, firstTarget, type CaptureTarget } from './capture.svelte';
  import { MAX_SUBJECT } from './captureKeys.svelte';
  import { openQueue, refused, waiting } from './captureQueue.svelte';
  import Icon from './Icon.svelte';
  import { hrefFor, linkClick } from './router.svelte';

  let dlg: HTMLDialogElement | undefined = $state();
  let input: HTMLTextAreaElement | undefined = $state();
  let text = $state('');
  let chosen = $state(firstTarget()?.id ?? '');
  let busy = $state(false);
  let say = $state<{ tone: 'ok' | 'bad'; words: string; more: boolean } | null>(null);

  const target = $derived(CAPTURE_TARGETS.find((t) => t.id === chosen && !t.disabled));
  const tooLong = $derived(text.trim().length > MAX_SUBJECT);
  const held = $derived(waiting().length + refused().length);

  $effect(() => {
    if (!dlg) return;
    if (capturing.open && !dlg.open) {
      void openQueue();
      say = null;
      dlg.showModal();
      void tick().then(() => input?.focus());
    } else if (!capturing.open && dlg.open) dlg.close();
  });

  function close() {
    capturing.open = false;
  }

  function backdrop(e: MouseEvent) {
    if (e.target === dlg) close();
  }

  function pick(t: CaptureTarget) {
    if (t.disabled) return;
    chosen = t.id;
  }

  /** Arrow keys move the choice, as in any radio group (the disabled ones are skipped). */
  function keyPick(e: KeyboardEvent) {
    const delta = e.key === 'ArrowDown' || e.key === 'ArrowRight' ? 1 : e.key === 'ArrowUp' || e.key === 'ArrowLeft' ? -1 : 0;
    if (delta === 0) return;
    e.preventDefault();
    const open = CAPTURE_TARGETS.filter((t) => !t.disabled);
    const at = open.findIndex((t) => t.id === chosen);
    const next = open[(at + delta + open.length) % open.length];
    if (!next) return;
    chosen = next.id;
    void tick().then(() => (e.currentTarget as HTMLElement | null)?.querySelector<HTMLElement>(`[data-capture-target="${next.id}"]`)?.focus());
  }

  async function save() {
    const t = text.trim();
    if (busy) return;
    if (!t) {
      say = { tone: 'bad', words: 'Type something to capture first.', more: false };
      input?.focus();
      return;
    }
    if (tooLong || !target?.save) return;
    busy = true;
    say = null;
    // the box is empty from the press, so the next thought can be typed while this one goes
    text = '';
    try {
      const r = await target.save(t);
      if (r.kind === 'sent') {
        say = { tone: 'ok', words: target.sent?.(r.id, r.replayed) ?? 'Captured.', more: false };
      } else if (r.kind === 'queued') {
        say = { tone: 'ok', words: 'Saved on this device. It is waiting to send, and goes when the server is back.', more: true };
      } else {
        say = { tone: 'bad', words: `${r.why} It is kept on the Capture page, to change or throw away.`, more: true };
      }
    } finally {
      busy = false;
      input?.focus();
    }
  }

  function toPage(e: MouseEvent) {
    linkClick(e, 'capture');
    if (e.defaultPrevented) close();
  }
</script>

<!-- the dialog handles Escape itself; the click is only the backdrop -->
<dialog
  bind:this={dlg}
  data-capture-dialog
  aria-labelledby="capture-title"
  onclose={() => {
    if (dlg?.open) return;
    capturing.open = false;
  }}
  onclick={backdrop}
>
  <form
    class="box"
    onsubmit={(e) => {
      e.preventDefault();
      void save();
    }}
  >
    <div class="top">
      <h2 id="capture-title">Capture</h2>
      <button class="icon-btn" type="button" aria-label="Close" onclick={close}>
        <span aria-hidden="true">&times;</span>
      </button>
    </div>
    <label class="field">
      <span class="sr-only">Capture a thought</span>
      <textarea
        bind:this={input}
        bind:value={text}
        rows="3"
        placeholder="Capture a thought"
        autocomplete="off"
        autocapitalize="sentences"
        enterkeyhint="send"
        onkeydown={(e) => {
          // Enter saves; Shift+Enter is a new line
          if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
            e.preventDefault();
            void save();
          }
        }}
      ></textarea>
    </label>
    {#if text.length >= MAX_SUBJECT - 20}<p class="count" class:bad={text.length >= MAX_SUBJECT} data-testid="subject-count" aria-live="polite">{text.length}/{MAX_SUBJECT}</p>{/if}
    {#if tooLong}<p class="bad">Too long: {MAX_SUBJECT} characters at most.</p>{/if}

    <div class="choices" role="radiogroup" aria-label="Save as" tabindex="-1" onkeydown={keyPick}>
      {#each CAPTURE_TARGETS as t (t.id)}
        {@const on = t.id === chosen && !t.disabled}
        <button
          type="button"
          role="radio"
          class="choice"
          class:on
          aria-checked={on}
          aria-disabled={t.disabled ? 'true' : undefined}
          disabled={!!t.disabled}
          tabindex={on ? 0 : -1}
          data-capture-target={t.id}
          onclick={() => pick(t)}
        >
          <Icon name={t.icon} />
          <span class="words">
            <span class="label">{t.label}</span>
            <span class="hint">{t.disabled ?? t.hint}</span>
          </span>
        </button>
      {/each}
    </div>

    <div class="acts">
      {#if held > 0}
        <a class="waits" href={hrefFor('capture')} onclick={toPage}>{held} kept on this device</a>
      {/if}
      <button class="btn btn-primary" type="submit" disabled={busy || !target}>Save</button>
    </div>

    <div class="msg" role="status" aria-live="polite">
      {#if say && say.tone === 'ok'}{say.words}{/if}
    </div>
    {#if say && say.tone === 'bad'}<p class="bad" role="alert">{say.words}</p>{/if}
  </form>
</dialog>

<style>
  dialog {
    position: fixed;
    inset: 0;
    margin: auto;
    padding: 0;
    width: min(32rem, calc(100vw - 2 * var(--sp-3)));
    max-width: none;
    height: fit-content;
    max-height: 85dvh;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
    color: var(--text);
    background: var(--glass-solid);
    overflow: auto;
  }

  dialog::backdrop {
    background: var(--scrim);
  }

  .box {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    padding: var(--sp-3) var(--sp-4) var(--sp-4);
  }

  .top {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  h2 {
    margin: 0;
    font-size: var(--fs-l);
  }

  .icon-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 44px;
    height: 44px;
    border: 0;
    border-radius: var(--radius-s);
    background: transparent;
    color: var(--text-dim);
    font-size: 1.5rem;
    line-height: 1;
  }

  .icon-btn:hover {
    color: var(--text);
    background: var(--ink-3);
  }

  textarea {
    width: 100%;
    min-height: 88px;
    padding: var(--sp-2) var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-2);
    color: var(--text);
    /* 16px so iOS does not zoom on focus */
    font-size: 16px;
    resize: vertical;
  }

  textarea::placeholder {
    color: var(--text-dim);
  }

  .choices {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(10rem, 1fr));
    gap: var(--sp-2);
  }

  .choice {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    min-height: 56px;
    padding: var(--sp-2) var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    color: var(--text-dim);
    text-align: left;
  }

  .choice.on {
    border-color: var(--live);
    background: var(--live-soft);
    color: var(--text);
  }

  .choice:disabled {
    opacity: 0.6;
    cursor: not-allowed;
  }

  .words {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .label {
    font-weight: 600;
    color: var(--text);
  }

  .hint {
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  .acts {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: var(--sp-3);
  }

  .acts .btn {
    min-height: 44px;
    min-width: 6rem;
  }

  .waits {
    margin-right: auto;
    min-height: 44px;
    display: inline-flex;
    align-items: center;
    font-size: var(--fs-s);
  }

  .msg:empty {
    display: none;
  }

  .bad {
    margin: 0;
    color: var(--down);
  }
  .count {
    margin: 0;
    text-align: right;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }
</style>
