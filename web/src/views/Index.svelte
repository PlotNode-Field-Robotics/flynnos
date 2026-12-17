<script lang="ts">
  // The old index page (/index): All screens is one page now, at /more (FT-541
  // audit: no two pages with one name). An old link or bookmark lands there.
  import { onMount } from 'svelte';
  import { redirect } from '../lib/router.svelte';

  onMount(() => redirect('more'));
</script>

<p class="hint">All screens moved. Opening it…</p>
