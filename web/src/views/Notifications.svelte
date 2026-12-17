<script lang="ts">
  // Notifications as a page of its own (FT-541): where the bell goes on a
  // phone, like every other place. A big screen opens the same rows in a
  // centred box instead (Sidebar.svelte).
  import NoticeList from '../lib/NoticeList.svelte';
</script>

<div class="page">
  <h1 class="sr">Notifications</h1>
  <section class="panel">
    <NoticeList />
  </section>
</div>

<style>
  .page {
    max-width: 40rem;
    margin: 0 auto;
  }

  .panel {
    padding: var(--sp-2) var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
    background: var(--ink-2);
  }

  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
</style>
