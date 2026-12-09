<script lang="ts">
  import type { Component } from "svelte";
  import { router, navClick, VIEWS, VIEW_LABELS, type ViewId } from "./lib/router.svelte";

  import Home from "./views/Home.svelte";
  import { raiseKeyboard } from "./lib/keyboard-bridge";

  // Home ships in the first load (it is the first screen); every other view is its own chunk.
  const loaders: Record<ViewId, () => Promise<{ default: Component }>> = {
    home: () => Promise.resolve({ default: Home }),
    sheet: () => import("./views/SheetDemo.svelte"),
    board: () => import("./views/Board.svelte"),
    tickets: () => import("./views/Tickets.svelte"),
    parts: () => import("./views/Parts.svelte"),
    docs: () => import("./views/Docs.svelte"),
  };

  // `router.view` reads the whole query string; this derived only changes when the VIEW changes,
  // so typing in a filter or selecting a row does not remount the screen.
  const view = $derived(router.view);
  // Load the current view's chunk. The old screen stays up until the new one is ready.
  let Current = $state.raw<Component | null>(null);
  let failure = $state("");
  $effect(() => {
    let stale = false;
    loaders[view]().then(
      (m) => {
        if (stale) return;
        failure = "";
        Current = m.default;
      },
      (err: unknown) => {
        if (!stale) failure = String(err);
      },
    );
    return () => {
      stale = true;
    };
  });

  const paletteOpen = $derived(router.param("palette") === "1");

  function openPalette() {
    raiseKeyboard(); // must happen synchronously inside the tap (iOS)
    router.go({ palette: "1" }, false, "palette");
  }

  function onKey(e: KeyboardEvent) {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      if (paletteOpen) router.close({ palette: null }, "palette");
      else openPalette();
    }
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="shell">
  <header>
    <h1>Svelte iPhone trial</h1>
    <button type="button" aria-label="Open command palette" onclick={openPalette}>
      Search
    </button>
  </header>

  <main id="main">
    {#if failure}
      <p role="alert">Could not load this view: {failure}</p>
    {:else if Current}
      <Current />
    {/if}
  </main>

  <nav aria-label="Views">
    {#each VIEWS as v (v)}
      <a
        href={router.href({ v: v === "home" ? null : v, palette: null, sheet: null, sel: null, q: null })}
        aria-current={router.view === v ? "page" : undefined}
        onclick={(e) => navClick(e, v)}>{VIEW_LABELS[v]}</a
      >
    {/each}
  </nav>
</div>

{#if paletteOpen}
  {#await import("./lib/CommandPalette.svelte") then m}
    {@const Palette = m.default}
    <Palette onclose={() => router.close({ palette: null }, "palette")} />
  {/await}
{/if}

<style>
  .shell {
    height: 100dvh;
    display: grid;
    grid-template-rows: auto 1fr auto;
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: calc(var(--safe-t) + 8px) 16px 8px;
    border-bottom: 1px solid var(--line);
  }
  h1 {
    font-size: 1.1rem;
  }
  main {
    min-height: 0;
    overflow: auto;
    padding: 16px;
    -webkit-overflow-scrolling: touch;
  }
  nav {
    display: flex;
    border-top: 1px solid var(--line);
    background: var(--panel);
    padding-bottom: var(--safe-b);
  }
  nav a {
    flex: 1;
    display: grid;
    place-items: center;
    min-height: var(--nav-h);
    color: var(--muted);
    text-decoration: none;
    font-size: 0.85rem;
  }
  nav a[aria-current="page"] {
    color: var(--accent);
    font-weight: 700;
  }
</style>
