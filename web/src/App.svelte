<script lang="ts">
  import { onMount } from 'svelte';
  import Details from './lib/Details.svelte';
  import Loading from './lib/Loading.svelte';
  import Nav from './lib/Nav.svelte';
  import Sheet from './lib/Sheet.svelte';
  import { connectEvents } from './lib/events';
  import { closeSheet, hrefFor, linkClick, route } from './lib/router.svelte';
  import {
    applyUpdate,
    checkBuild,
    checkSession,
    startWatching,
    startWorker,
    status,
    updateReady,
  } from './lib/status.svelte';
  import Home from './views/Home.svelte';
  import More from './views/More.svelte';
  import Simple from './views/Simple.svelte';

  // Until sign-in exists the person can open the empty shell by choice.
  let shellOpen = $state(false);

  onMount(() => {
    void checkBuild();
    void checkSession();
    void startWorker();
    startWatching();
  });

  // The change stream runs only for a signed-in person; each notice is a cue
  // to refetch what the page shows (no view fetches data yet).
  $effect(() => {
    if (status.auth !== 'signed_in') return;
    return connectEvents({
      changed: (n) => (status.lastSeq = n.seq),
      resync: (n) => (status.lastSeq = n.seq),
      closed: () => void checkSession(),
    });
  });

  const gate = $derived(status.auth === 'signed_in' ? false : !shellOpen);
  const sheet = $derived(route.view === 'more' && (route.sheet === 'build' || route.sheet === 'install') ? route.sheet : null);
  const sheetTitle = $derived(sheet === 'build' ? 'This build' : 'Install on a device');
</script>

{#if gate}
  <Loading onenter={() => (shellOpen = true)} />
{:else}
  <a class="skip" href="#main">Skip to content</a>
  <Nav variant="sidebar" />
  {#if updateReady()}
    <div class="update" role="status">
      <span>Update ready</span>
      <button class="btn btn-primary" type="button" onclick={() => void applyUpdate()}>Reload</button>
    </div>
  {/if}
  <main id="main" class="main">
    {#if route.view === 'home'}
      <Home />
    {:else if route.view === 'search'}
      <Simple
        heading="Search"
        title="Search is not available yet"
        why="Search reads your records, so it needs sign-in. Neither is built yet."
        field="Search"
      />
    {:else if route.view === 'capture'}
      <Simple
        heading="Capture"
        title="Capture is not available yet"
        why="Capturing writes a record as you, so it needs sign-in. It is not built yet."
        field="Capture a thought"
      />
    {:else if route.view === 'assets'}
      <Simple
        heading="Assets"
        title="No assets to show"
        why="Assets are your records, and they appear after sign-in. Nothing is shown before that."
      />
    {:else if route.view === 'more'}
      <More />
    {:else}
      <div class="lost">
        <h1>Not found</h1>
        <p>There is no page here. <a href={hrefFor('home')} onclick={(e) => linkClick(e, 'home')}>Go Home</a></p>
      </div>
    {/if}
  </main>
  <Nav variant="bar" />
  <Sheet open={sheet !== null} title={sheetTitle} onclose={closeSheet}>
    {#if sheet}<Details which={sheet} />{/if}
  </Sheet>
{/if}

<style>
  .main {
    min-height: 100dvh;
    padding: calc(var(--safe-t) + var(--sp-5)) var(--sp-4) calc(var(--bar-h) + var(--safe-b) + var(--sp-5));
  }

  .update {
    position: fixed;
    z-index: 30;
    top: calc(var(--safe-t) + var(--sp-3));
    left: 50%;
    transform: translateX(-50%);
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-2) var(--sp-2) var(--sp-2) var(--sp-4);
    border-radius: var(--radius);
    border: 1px solid var(--live);
    background: var(--ink-3);
  }

  .lost {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  @media (min-width: 900px) {
    .main {
      padding: var(--sp-6) var(--sp-6) var(--sp-6) calc(var(--sidebar-w) + var(--sp-4) * 2 + var(--sp-6));
    }
  }
</style>
