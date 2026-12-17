<script lang="ts">
  // A note's text box (FT-716): what is typed is sent a moment after the person
  // stops, and when they leave the box. Never lost: the box keeps the words
  // typed until the send has gone into the queue.
  import { onDestroy, onMount } from 'svelte';
  import { typer, type Who } from './marks.svelte';

  let {
    value,
    label,
    placeholder = '',
    focus = false,
    oncommit,
    onleave,
    who,
  }: {
    value: string;
    label: string;
    placeholder?: string;
    /** Put the cursor in the box when it appears. */
    focus?: boolean;
    oncommit: (text: string) => void | Promise<void>;
    onleave?: () => void;
    /** Whose words these are: they are kept as a draft until the queue holds them. */
    who?: () => Who;
  } = $props();

  let el = $state<HTMLTextAreaElement | null>(null);
  /** What is typed while the box has the cursor; the stored words otherwise. */
  let draft = $state<string | null>(null);
  const send = typer((t) => oncommit(t), () => who?.());

  /** Tall enough for its words, up to a limit. */
  function fit() {
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${Math.min(el.scrollHeight + 2, 240)}px`;
  }

  $effect(() => {
    void (draft ?? value);
    fit();
  });

  onMount(() => {
    // a sheet that is still opening cannot take the cursor or measure the words yet
    const t = setTimeout(() => {
      if (focus) el?.focus();
      fit();
    }, 120);
    return () => clearTimeout(t);
  });
  onDestroy(() => send.dispose());
</script>

<textarea
  bind:this={el}
  rows="2"
  maxlength="4000"
  aria-label={label}
  {placeholder}
  value={draft ?? value}
  onfocus={() => (draft = value)}
  oninput={(e) => {
    draft = e.currentTarget.value;
    send.input(draft);
  }}
  onblur={() => {
    send.flush();
    draft = null;
    onleave?.();
  }}
></textarea>

<style>
  textarea {
    display: block;
    width: 100%;
    min-height: 44px;
    padding: var(--sp-2) var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    color: var(--text);
    font: inherit;
    /* 16px: iOS does not zoom */
    font-size: max(16px, var(--fs-m));
    line-height: 1.45;
    resize: none;
  }

  textarea:focus-visible {
    outline: none;
    border-color: var(--live);
  }
</style>
