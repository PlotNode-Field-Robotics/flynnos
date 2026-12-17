<script lang="ts">
  // The picture on a device tile, drawn like Icon.svelte: one 24 by 24 path,
  // stroke only, nothing fetched. `kind` comes from deviceKind() in
  // devices.ts; a kind this file does not know draws the plain screen.
  import type { DeviceKind } from './devices';

  let { kind, size = 60 }: { kind: DeviceKind; size?: number } = $props();

  const PATHS: Record<DeviceKind, string> = {
    server: 'M4 4h16v6H4zM4 14h16v6H4zM7.5 7h.01M7.5 17h.01M11 7h6M11 17h6',
    pi: 'M3 6h18v12H3zM6 9h.01M8.5 9h.01M11 9h.01M13.5 9h.01M16 9h.01M18.5 9h.01M6.5 12.5h5v3.5h-5zM15 12.5h3.5v3.5H15z',
    tablet: 'M7 3h10a1.5 1.5 0 0 1 1.5 1.5v15A1.5 1.5 0 0 1 17 21H7a1.5 1.5 0 0 1-1.5-1.5v-15A1.5 1.5 0 0 1 7 3zM11 18h2',
    hub: 'M4 11 12 4.5l8 6.5v9H4zM9 15a4.2 4.2 0 0 1 6 0M7 12.8a7 7 0 0 1 10 0M12 17.5h.01',
    laptop: 'M5 5h14v10H5zM2.5 19h19l-2.5-4H5z',
    thinkpad: 'M5 4.5h14v10.5H5zM2.5 19.5h19l-2.5-4.5H5zM12 17.4h.01M8.5 7.5h7',
    kvm: 'M3 4h11v8H3zM7 15h3M8.5 12v3M17 6.5h4M19 4.5l2 2-2 2M21 13.5h-4M19 11.5l-2 2 2 2M3 18h18v2.5H3z',
    tv: 'M2.5 5h19v12h-19zM7 21l2-4M17 21l-2-4',
    minipc: 'M4 9h16v8.5a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 17.5zM4 9l2.5-4h11L20 9M7.5 14h.01M11 14h5.5',
    sensor: 'M7 7h10v10H7zM9.5 3v4M14.5 3v4M9.5 17v4M14.5 17v4M3 9.5h4M3 14.5h4M17 9.5h4M17 14.5h4M9 12.5l1.3-2 1.7 3.5 1.5-3 1.5 1.5',
    // the plain one: a screen on a stand
    device: 'M4 6h16v9H4zM9 19h6M12 15v4',
  };
</script>

<svg
  class="device-icon"
  viewBox="0 0 24 24"
  width={size}
  height={size}
  fill="none"
  stroke="currentColor"
  stroke-width="1.4"
  stroke-linecap="round"
  stroke-linejoin="round"
  aria-hidden="true"
  data-kind={kind}
>
  <path d={PATHS[kind] ?? PATHS.device} />
</svg>

<style>
  .device-icon {
    flex: none;
  }
</style>
