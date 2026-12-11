<script lang="ts">
  // The few icons the shell needs, as paths in this file: no icon font, no
  // icon package, nothing fetched. A screen file names one in its `menu`
  // field; a name this file does not know draws the plain dot.
  let { name }: { name: string } = $props();

  const PATHS: Record<string, string> = {
    home: 'M4 11.5 12 5l8 6.5V19a1 1 0 0 1-1 1h-4v-5H9v5H5a1 1 0 0 1-1-1z',
    tickets: 'M4 7h16v3a2 2 0 0 0 0 4v3H4v-3a2 2 0 0 0 0-4zM14 7v10',
    codex: 'M5 5.5A1.5 1.5 0 0 1 6.5 4H19v14H6.5A1.5 1.5 0 0 0 5 19.5zm0 14A1.5 1.5 0 0 0 6.5 21H19v-3M9 8h6',
    gem: 'M7 4h10l4 5-9 11L3 9zM3 9h18M12 20 9 9l3-5 3 5z',
    notes: 'M6 4h9l4 4v12H6zM15 4v4h4M9 12h7M9 16h5',
    search: 'M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zm9 16-4-4',
    capture: 'M12 5v14M5 12h14',
    assets: 'M4 8l8-4 8 4v8l-8 4-8-4zm0 0 8 4m0 0 8-4m-8 4v8',
    views: 'M4 5h16v14H4zM4 10h16M10 10v9',
    github: 'M7 4v10m0 0a3 3 0 1 0 0 6 3 3 0 0 0 0-6zm10-6a3 3 0 1 0 0-6 3 3 0 0 0 0 6zm0 0c0 4-10 3-10 8',
    changes: 'M4 12a8 8 0 1 0 2.4-5.7M4 4v4h4M12 8v4l3 2',
    more: 'M6 12h.01M12 12h.01M18 12h.01',
    menu: 'M4 7h16M4 12h16M4 17h16',
    dot: 'M12 12h.01',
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
  <path d={PATHS[name] ?? PATHS.dot} />
</svg>

<style>
  .icon {
    flex: none;
  }
</style>
