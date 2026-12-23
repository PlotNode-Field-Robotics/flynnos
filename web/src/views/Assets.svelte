<script lang="ts">
  import { navigateHref } from '../lib/router.svelte';
  import Simple from './Simple.svelte';

  // no list of its own: the generic Views screen draws the asset kind from the
  // copy of the index on this device
  const LIST = '/views?kind=asset';

  function open(e: MouseEvent) {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    navigateHref(LIST);
  }
</script>

<Simple
  heading="Assets"
  title="Assets has no screen of its own yet"
  why="This page does not list your asset records. The plain list on the Views screen does, from the copy on this device."
>
  <p><a class="btn" href={LIST} onclick={open}>Open the list of assets</a></p>
</Simple>
