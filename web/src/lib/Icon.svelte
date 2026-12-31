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
    devices: 'M4 6h16v9H4zM9 19h6M12 15v4',
    // a bench meter: the case, its screen and two jacks
    meter: 'M4 5h16v14H4zM7 8h7v5H7zM16.5 9h.01M9 16.5h.01M15 16.5h.01',
    views: 'M4 5h16v14H4zM4 10h16M10 10v9',
    // a briefcase: who is on which job
    work: 'M4 8h16v11H4zM9 8V5h6v3M4 13h16',
    // a box with a tick: what waits for a yes or a no
    review: 'M5 5h14v14H5zM8.5 12l2.5 2.5 4.5-5',
    github: 'M7 4v10m0 0a3 3 0 1 0 0 6 3 3 0 0 0 0-6zm10-6a3 3 0 1 0 0-6 3 3 0 0 0 0 6zm0 0c0 4-10 3-10 8',
    changes: 'M4 12a8 8 0 1 0 2.4-5.7M4 4v4h4M12 8v4l3 2',
    more: 'M6 12h.01M12 12h.01M18 12h.01',
    menu: 'M4 7h16M4 12h16M4 17h16',
    lock: 'M6 11h12v9H6zM8.5 11V8a3.5 3.5 0 0 1 7 0v3',
    unlock: 'M6 11h12v9H6zM8.5 11V8a3.5 3.5 0 0 1 6.8-1.2',
    eye: 'M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12zM12 9.5a2.5 2.5 0 1 0 0 5 2.5 2.5 0 0 0 0-5z',
    'eye-off': 'M4 4l16 16M10.6 6.1A9 9 0 0 1 12 6c6 0 9.5 6 9.5 6a16 16 0 0 1-2.6 3.3M6.2 7.6C3.9 9.3 2.5 12 2.5 12S6 18 12 18a8.6 8.6 0 0 0 3.6-.8',
    grip: 'M9 6h.01M15 6h.01M9 12h.01M15 12h.01M9 18h.01M15 18h.01',
    bell: 'M6 16V11a6 6 0 1 1 12 0v5l1.5 2h-15zM10 20a2 2 0 0 0 4 0',
    // a cog wheel: eight teeth on a ring, and the hub
    settings:
      'M18.7 9.97L21.28 9.96L21.28 14.04L18.7 14.03L18.17 15.3L20 17.12L17.12 20L15.3 18.17L14.03 18.7L14.04 21.28L9.96 21.28L9.97 18.7L8.7 18.17L6.88 20L4 17.12L5.83 15.3L5.3 14.03L2.72 14.04L2.72 9.96L5.3 9.97L5.83 8.7L4 6.88L6.88 4L8.7 5.83L9.97 5.3L9.96 2.72L14.04 2.72L14.03 5.3L15.3 5.83L17.12 4L20 6.88L18.17 8.7zM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z',
    back: 'M19 12H5m6-6-6 6 6 6',
    close: 'M6 6l12 12M18 6 6 18',
    forward: 'M5 12h14m-6-6 6 6-6 6',
    // a pointer: Claude has put a page on this tab ("Show me")
    follow: 'M5 3l13 7.5-5.5 1.5L10 18zM12.5 12l5 5',
    chevron: 'M9 6l6 6-6 6',
    panel: 'M4 5h16v14H4zM15 5v14',
    help: 'M8.5 9a3.5 3.5 0 1 1 5.2 3.1c-1.1.6-1.7 1.3-1.7 2.9M12 19h.01',
    star: 'm12 4 2.5 5.1 5.6.8-4 4 .9 5.6-5-2.7-5 2.7.9-5.6-4-4 5.6-.8z',
    note: 'M5 5h14v10l-4 4H5zM15 19v-4h4M8 9h8M8 12h5',
    trash: 'M5 7h14M9 7V4h6v3M7 7l1 13h8l1-13M10 11v6M14 11v6',
    dot: 'M12 12h.01',
    // a clock: what is happening now
    now: 'M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16zM12 8v4l3 2',
    // a pulse: what is wrong on the devices
    kora: 'M3 12h4l2.5-6 5 12 2.5-6h4',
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
