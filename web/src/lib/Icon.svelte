<script lang="ts">
  // The few icons the shell needs, as paths in this file: no icon font, no
  // icon package, nothing fetched.
  import type { NavView } from './router.svelte';

  type Name = NavView;
  let { name }: { name: Name } = $props();

  const PATHS: Record<Name, string> = {
    home: 'M4 11.5 12 5l8 6.5V19a1 1 0 0 1-1 1h-4v-5H9v5H5a1 1 0 0 1-1-1z',
    search: 'M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zm9 16-4-4',
    capture: 'M12 5v14M5 12h14',
    assets: 'M4 8l8-4 8 4v8l-8 4-8-4zm0 0 8 4m0 0 8-4m-8 4v8',
    more: 'M6 12h.01M12 12h.01M18 12h.01',
  };
</script>

<svg
  class="icon"
  viewBox="0 0 24 24"
  width="22"
  height="22"
  fill="none"
  stroke="currentColor"
  stroke-width="1.8"
  stroke-linecap="round"
  stroke-linejoin="round"
  aria-hidden="true"
>
  <path d={PATHS[name]} />
</svg>

<style>
  .icon {
    flex: none;
  }
</style>
