<script lang="ts">
  // Where a capture goes: the Note or Ticket choice, the same one in the +
  // dialog and on the Capture page (FT-1677). The choices come from the
  // registry (capture.svelte.ts).
  import { tick } from 'svelte';
  import { CAPTURE_TARGETS, type CaptureTarget } from './capture.svelte';
  import Icon from './Icon.svelte';

  let { chosen = $bindable() }: { chosen: string } = $props();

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
</script>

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

<style>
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
</style>
