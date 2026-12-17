<script lang="ts">
  // Search: the same box as the palette (FindPanel), as a screen. On a phone
  // this is the search tab. It reads the index kept on this device.
  import FindPanel from '../lib/FindPanel.svelte';
</script>

<div class="page">
  <h1>Search</h1>
  <div class="box"><FindPanel inputLabel="Search" /></div>
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
  }

  .box {
    max-width: 70ch;
  }
</style>
