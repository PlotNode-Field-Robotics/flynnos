<script lang="ts">
  // The menu of one stored file. Forgetting is kept in it, not as a button
  // beside each row (FT-1554).
  let { name, onforget }: { name: string; onforget: () => void } = $props();
  let open = $state(false);
</script>

<details bind:open>
  <summary aria-label={`More for ${name}`}>More</summary>
  <button
    type="button"
    class="btn btn-quiet"
    data-testid="forget-open"
    onclick={() => {
      open = false;
      onforget();
    }}>Forget this file…</button
  >
</details>

<style>
  summary {
    min-height: 44px;
    display: flex;
    align-items: center;
    cursor: pointer;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }
</style>
