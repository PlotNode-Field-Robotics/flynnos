<script lang="ts">
  // Notes has its place in the menu now (FT-541); the screen itself is built
  // in stage 4. Until then it says so, and shows nothing it does not have
  // (RL-16).
  import Empty from '../lib/Empty.svelte';
</script>

<div class="page">
  <h1>Notes</h1>
  <Empty title="Coming in stage 4" why="Notes get their own screen in a later stage. There is nothing to show here yet." />
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
  }
</style>
