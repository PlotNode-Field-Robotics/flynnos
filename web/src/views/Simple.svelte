<script lang="ts">
  // Search, Capture and Assets are shells until sign-in and the data routes
  // exist. Each says what it will be and why it is empty today.
  import Empty from '../lib/Empty.svelte';

  let {
    heading,
    title,
    why,
    field,
  }: { heading: string; title: string; why: string; field?: string } = $props();
</script>

<div class="page">
  <h1>{heading}</h1>
  {#if field}
    <label class="field">
      <span class="sr-only">{field}</span>
      <input type="text" placeholder={field} disabled />
    </label>
  {/if}
  <Empty {title} {why} />
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
  }

  input {
    width: 100%;
    max-width: 60ch;
    min-height: 44px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-2);
  }

  input::placeholder {
    color: var(--text-dim);
  }
</style>
