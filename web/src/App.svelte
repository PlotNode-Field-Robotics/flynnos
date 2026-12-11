<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { startShortcuts } from './lib/actions.svelte';
  import { setSignedOutHandler } from './lib/api';
  import Details from './lib/Details.svelte';
  import FollowBar from './lib/FollowBar.svelte';
  import Nav from './lib/Nav.svelte';
  import Palette from './lib/Palette.svelte';
  import Sheet from './lib/Sheet.svelte';
  import Toolbar from './lib/Toolbar.svelte';
  import { connectEvents } from './lib/events';
  import { follow, onShow } from './lib/follow.svelte';
  import { approvalHref } from './lib/approvals';
  import { needs, refreshNeeds } from './lib/needs.svelte';
  import { startQueue } from './lib/captureQueue.svelte';
  import { registerGlobalActions } from './lib/globalActions';
  import { lightNow, paintChrome, refreshLight, startLight } from './lib/light.svelte';
  import { clearIndex, syncIndex } from './lib/localIndex.svelte';
  import { applyStart } from './lib/startPage.svelte';
  import { closeSheet, goTo, here, hrefFor, isApprovePath, isOpenView, linkClick, redirect, route } from './lib/router.svelte';
  import {
    applyUpdate,
    checkBuild,
    checkSession,
    startWatching,
    startWorker,
    status,
    updateReady,
  } from './lib/status.svelte';
  import Changes from './views/Changes.svelte';
  import Approve from './views/Approve.svelte';
  import LoadScreen from './lib/LoadScreen.svelte';
  import { boot, startBoot } from './lib/boot.svelte';
  import Capture from './views/Capture.svelte';
  import Enrol from './views/Enrol.svelte';
  import ExtAuthorize from './views/ExtAuthorize.svelte';
  import Decisions from './views/Decisions.svelte';
  import Github from './views/Github.svelte';
  import Help from './views/Help.svelte';
  import Index from './views/Index.svelte';
  import Home from './views/Home.svelte';
  import Loops from './views/Loops.svelte';
  import Item from './views/Item.svelte';
  import More from './views/More.svelte';
  import Review from './views/Review.svelte';
  import Search from './views/Search.svelte';
  import Security from './views/Security.svelte';
  import SignIn from './views/SignIn.svelte';
  import Simple from './views/Simple.svelte';
  import Work from './views/Work.svelte';
  import Views from './views/Views.svelte';

  onMount(() => {
    // one place for "the server says sign in": any screen that gets a 401
    // (sign_in_required) from the API drops back to the sign-in page
    // set the answer directly: asking the server again would get the same
    // 401 and call this again, forever
    setSignedOutHandler(() => {
      status.auth = 'signed_out';
      status.reach = 'up';
    });
    const stopBoot = startBoot();
    void checkBuild();
    void checkSession();
    // the approval page runs under its own rules, with no worker at all
    // (worker-src 'none'): it never registers one
    if (!isApprovePath(location.pathname)) void startWorker();
    startWatching();
    const stop = startShortcuts();
    return () => {
      setSignedOutHandler(undefined);
      stopBoot();
      stop();
    };
  });

  const open = $derived(isOpenView(route.view));
  const signedIn = $derived(status.auth === 'signed_in');

  // Signed-out routing. Every screen except sign-in and enrol needs a session.
  // Signed out on any other path: remember the path, go to sign-in. Signed in
  // on sign-in: go where the person was heading.
  $effect(() => {
    if (status.auth === 'signed_out' && !open) {
      status.returnTo = here();
      redirect('signin');
    } else if (signedIn && route.view === 'signin') {
      const to = status.returnTo;
      status.returnTo = null;
      goTo(to);
    }
  });

  // Start page: once per load, after sign-in, open the screen chosen on this device.
  $effect(() => {
    if (signedIn) untrack(applyStart);
  });

  // Actions and shortcuts exist only while signed in.
  $effect(() => {
    if (!signedIn) return;
    return registerGlobalActions();
  });

  // The copy of the item index on this device belongs to the signed-in
  // person: when the server says signed out, it is dropped. (Unreachable is
  // not signed out: offline, the copy stays and stays searchable.)
  // Signing in starts from nothing too, so a copy can never carry over from
  // one person's session to the next (the API has no stable identity to tie
  // it to).
  let wasOut = false;
  $effect(() => {
    if (status.auth === 'signed_out') {
      wasOut = true;
      void clearIndex();
    } else if (status.auth === 'signed_in' && wasOut) {
      wasOut = false;
      void clearIndex().then(() => syncIndex());
    }
  });

  // Light as status (FT-263): while signed in, the tab icon, the tab title and
  // the status-bar tint follow what Home's own routes say. The ask lives here so
  // it works on every screen, not only on Home.
  $effect(() => {
    if (!signedIn) return;
    return startLight();
  });
  $effect(() => {
    if (!signedIn) return;
    return paintChrome(lightNow());
  });
  $effect(() => {
    const seq = status.lastSeq;
    if (!signedIn || seq === null) return;
    const t = setTimeout(() => {
      if (document.visibilityState === 'visible') void refreshLight();
    }, 800);
    return () => clearTimeout(t);
  });

  // Back online: catch up.
  onMount(() => {
    const on = () => {
      if (status.auth === 'signed_in') void syncIndex();
    };
    addEventListener('online', on);
    return () => removeEventListener('online', on);
  });

  // The offline capture queue runs while signed in: it sends what waited (on
  // sign-in, when the browser is back online, after a pause). It is not
  // cleared by being signed out; only signing out on purpose clears it, after
  // a warning (views/Security.svelte). It survives a server-side sign-out while
  // the Find index is cleared because every Portal session is Flynn (the one
  // FLYNN principal) and the queued text is his own; the queue is only shown
  // or sent while signed in.
  $effect(() => {
    if (!signedIn) return;
    // untracked: starting reads the queue, and a change to it must not restart the queue
    return untrack(startQueue);
  });

  // The change stream runs only for a signed-in person; each notice is a cue
  // to refetch what the page shows (no view fetches data yet).
  $effect(() => {
    if (!signedIn) return;
    return connectEvents({
      changed: (n) => {
        status.lastSeq = n.seq;
        void syncIndex();
        void refreshNeeds();
      },
      resync: (n) => {
        status.lastSeq = n.seq;
        void syncIndex();
        void refreshNeeds();
      },
      opened: () => (boot.stream = 'open'),
      closed: () => {
        boot.stream = 'closed';
        void checkSession();
      },
      // "Show me" (FT-283): follow.svelte.ts decides whether this tab moves
      show: onShow,
    });
  });

  // "1 thing needs you" (FT-318): the waiting approvals, asked when signed in
  // and whenever the app comes back to the front (the stream may have slept)
  $effect(() => {
    if (!signedIn) return;
    void refreshNeeds();
    const onVisible = () => {
      if (document.visibilityState === 'visible') void refreshNeeds();
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => document.removeEventListener('visibilitychange', onVisible);
  });

  const sheet = $derived(route.view === 'more' && (route.sheet === 'build' || route.sheet === 'install') ? route.sheet : null);
  const sheetTitle = $derived(sheet === 'build' ? 'This build' : 'Install on a device');
</script>

{#if boot.visible}
  <LoadScreen />
{/if}

{#if open || !signedIn}
  <!-- no session: sign-in, enrol, the extension's authorize tap, or the door while the answer is pending -->
  {#if route.view === 'enrol'}
    <Enrol />
  {:else if route.view === 'ext-authorize'}
    <ExtAuthorize />
  {:else}
    <SignIn />
  {/if}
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
    <div class="top">
      <FollowBar />
      <Toolbar label="Everywhere" ids={['palette.open']} />
    </div>
    {#if needs.count > 0 && needs.first && route.view !== 'approve'}
      <!-- a full page load on purpose: the approval page gets its own page rules -->
      <a class="needs" href={approvalHref(needs.first)}>
        <span class="needs-title">{needs.count === 1 ? '1 thing needs you' : `${needs.count} things need you`}</span>
        <span class="needs-why">
          A power change waits for your Face ID{needs.thisDevice ? '' : ' on the iPhone set up for approvals'}.
        </span>
      </a>
    {/if}
    {#if route.view === 'approve'}
      <Approve />
    {:else if route.view === 'home'}
      <Home />
    {:else if route.view === 'search'}
      <Search />
    {:else if route.view === 'capture'}
      <Capture />
    {:else if route.view === 'assets'}
      <Simple
        heading="Assets"
        title="No assets to show"
        why="Assets are your records. They appear here when the data routes are built."
      />
    {:else if route.view === 'more'}
      <More />
    {:else if route.view === 'security'}
      <Security />
    {:else if route.view === 'changes'}
      <Changes />
    {:else if route.view === 'work'}
      <Work />
    {:else if route.view === 'loops'}
      <Loops />
    {:else if route.view === 'decisions'}
      <Decisions />
    {:else if route.view === 'github'}
      <Github />
    {:else if route.view === 'help'}
      <Help />
    {:else if route.view === 'item'}
      <Item />
    {:else if route.view === 'review'}
      <Review />
    {:else if route.view === 'views'}
      <!-- Views reads its address once: a show, or Back or Forward across one, redraws it -->
      {#key follow.moves}<Views />{/key}
    {:else if route.view === 'index'}
      <Index />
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
  <Palette />
{/if}

<style>
  .main {
    min-height: 100dvh;
    padding: calc(var(--safe-t) + var(--sp-3)) var(--sp-4) calc(var(--bar-h) + var(--safe-b) + var(--sp-5));
  }

  .top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    margin-bottom: var(--sp-3);
  }

  .update {
    position: fixed;
    z-index: 30;
    top: calc(var(--safe-t) + var(--sp-3) + 3.5rem);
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

  .needs {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-height: 44px;
    margin-bottom: var(--sp-3);
    padding: var(--sp-3) var(--sp-4);
    border: 1px solid var(--needs);
    border-radius: var(--radius);
    background: var(--ink-2);
    color: var(--text);
    text-decoration: none;
  }

  .needs-title {
    color: var(--needs);
    font-weight: 600;
  }

  .needs-why {
    color: var(--text-dim);
    font-size: var(--fs-s);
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
