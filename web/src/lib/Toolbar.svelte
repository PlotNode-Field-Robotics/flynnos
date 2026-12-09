<script lang="ts">
  // The shared row of visible action buttons (FT-455). A screen lists the ids
  // of the actions it offers; the buttons come from the registry, so the label,
  // the click and the shortcut hint are declared once, in actions.svelte.ts.
  // Every button is at least 44 by 44 and carries data-action for the phone
  // check.
  import { actions, isEnabled, shortcutLabel } from './actions.svelte';

  let {
    ids,
    label,
    primary = [],
    busy = false,
  }: {
    ids: string[];
    /** Names the group for screen readers. */
    label: string;
    /** Ids drawn as the main button. */
    primary?: string[];
    /** Disables every button while a step runs. */
    busy?: boolean;
  } = $props();

  const shown = $derived(
    ids.flatMap((id) => {
      const a = actions().find((x) => x.id === id);
      return a && isEnabled(a) ? [a] : [];
    }),
  );
</script>

<div class="toolbar" role="toolbar" aria-label={label}>
  {#each shown as a (a.id)}
    <button
      class="btn"
      class:btn-primary={primary.includes(a.id)}
      type="button"
      data-action={a.id}
      disabled={busy}
      onclick={() => void a.run()}
    >
      <span>{a.label}</span>
      {#if a.shortcut}<kbd class="kbd">{shortcutLabel(a.shortcut)}</kbd>{/if}
    </button>
  {/each}
</div>
