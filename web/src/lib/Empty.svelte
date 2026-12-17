<script lang="ts">
  // An empty state says honestly why it is empty. It never shows sample rows.
  let { title, why }: { title: string; why: string } = $props();
</script>

<section class="empty">
  <h2>{title}</h2>
  <p>{why}</p>
</section>

<style>
  .empty {
    border: 1px dashed var(--line-strong);
    border-radius: var(--radius);
    padding: var(--sp-5);
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    color: var(--text-dim);
    max-width: 60ch;
  }

  h2 {
    color: var(--text);
  }
</style>
