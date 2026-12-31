<script lang="ts">
  import { onMount, untrack, type Component } from 'svelte';
  import { startShortcuts } from './lib/actions.svelte';
  import { setSignedOutHandler } from './lib/api';
  import Details from './lib/Details.svelte';
  import CaptureDialog from './lib/CaptureDialog.svelte';
  import Palette from './lib/Palette.svelte';
  import Sheet from './lib/Sheet.svelte';
  import Sidebar from './lib/Sidebar.svelte';
  import TopBar from './lib/TopBar.svelte';
  import { isRail, shell, watchWidth } from './lib/shell.svelte';
  import { clearSignedOut, finishOwedClear, onOtherTabSignedOut } from './lib/deviceClear.svelte';
  import { connectEvents } from './lib/events';
  import { markHook, sendKeptMarks, wipeMarks } from './lib/markHook';
  import { follow, onShow, startFollow } from './lib/follow.svelte';
  import { refreshNeeds } from './lib/needs.svelte';
  import { clearCategories } from './lib/categories.svelte';
  import { startQueue } from './lib/captureQueue.svelte';
  import { registerGlobalActions } from './lib/globalActions';
  import { light, lightNow, paintChrome, refreshLight, startLight } from './lib/light.svelte';
  import { clearIndex, syncIndex } from './lib/localIndex.svelte';
  import { prune } from './lib/noticeClear.svelte';
  import { noticeCount, notices } from './lib/notifications.svelte';
  import { clearKept } from './lib/offlineArticles';
  import { splitItem } from './lib/ticketSplit.svelte';
  import { applyStart } from './lib/startPage.svelte';
  import { litKey, MENU } from './lib/menu';
  import { closeSheet, goTo, here, hrefFor, isApprovePath, isOpenView, linkClick, redirect, route, screenOf } from './lib/router.svelte';
  import {
    applyUpdate,
    checkBuild,
    checkSession,
    signedOutNow,
    startWatching,
    startWorker,
    status,
    updateReady,
  } from './lib/status.svelte';
  import LoadScreen from './lib/LoadScreen.svelte';
  import { boot, startBoot } from './lib/boot.svelte';
  import SignIn from './views/SignIn.svelte';

  // Every view in views/, by file name; web/src/screens/<id>.json names the one that draws a screen.
  // GEM (views/Help.svelte, with the marks code) and the bench guides (views/Guides.svelte, with their
  // steps and panel pictures) are loaded when first opened, so they are not in the first load.
  const pages = import.meta.glob<Component>(['./views/*.svelte', '!./views/Help.svelte', '!./views/Guides.svelte'], {
    eager: true,
    import: 'default',
  });
  const late = import.meta.glob<Component>(['./views/Help.svelte', './views/Guides.svelte'], { import: 'default' });
  let lateLoaded = $state<Record<string, Component>>({});
  let lateFailed = $state<Record<string, boolean>>({});
  /** The change stream is not answering (a restart, a dead connection) and is being tried again. */
  let reconnecting = $state(false);
  /** The build "Update ready" was put aside for; a newer one shows the row again. */
  let putAside = $state<string | null>(null);

  onMount(() => {
    // one place for "the server says sign in": any screen that gets a 401
    // (sign_in_required) from the API drops back to the sign-in page
    // set the answer directly: asking the server again would get the same
    // 401 and call this again, forever
    setSignedOutHandler(signedOutNow);
    const stopBoot = startBoot();
    void checkBuild();
    // a clear a closed tab still owes is finished first: until it is, the answer
    // stays "checking" and no saved copy is shown
    void finishOwedClear().then(checkSession);
    // one tab signing out drops the others' copies too
    const stopTabs = onOtherTabSignedOut(() => {
      if (status.auth !== 'signed_out') signedOutNow();
    });
    // the approval page runs under its own rules, with no worker at all
    // (worker-src 'none'): it never registers one
    if (!isApprovePath(location.pathname)) void startWorker();
    startWatching();
    const stop = startShortcuts();
    const stopWidth = watchWidth();
    return () => {
      setSignedOutHandler(undefined);
      stopTabs();
      stopBoot();
      stop();
      stopWidth();
    };
  });

  const open = $derived(isOpenView(route.view));
  const signedIn = $derived(status.auth === 'signed_in');
  // A ticket's address on a wide screen draws the Tickets list with the ticket
  // beside it (FT-656): the list screen stays mounted as rows are opened, so
  // it keeps its scroll, filters and open groups.
  const split = $derived(splitItem());
  const screen = $derived(screenOf(split ? 'views' : route.view));
  const wanted = $derived(screen ? `./views/${screen.component}.svelte` : '');
  const Page = $derived(screen ? (pages[wanted] ?? lateLoaded[wanted]) : undefined);
  const failedPage = $derived(screen !== undefined && !Page && lateFailed[wanted] === true);
  const loadingPage = $derived(screen !== undefined && !Page && !failedPage && wanted in late);
  $effect(() => {
    const name = wanted;
    const load = late[name];
    if (load && !untrack(() => lateLoaded[name])) {
      void load().then(
        (c) => (lateLoaded[name] = c),
        () => (lateFailed[name] = true),
      );
    }
  });
  const pageKey = $derived(`${screen?.remount_on_show ? follow.moves : 0}:${shell.visit}:${split ? 'tickets' : litKey()}`);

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
    // the sign-in state is all this effect follows. The clearing is untracked:
    // it writes what it reads (clearIndex bumps localIndex.version), and tracked
    // that ran the effect again about a thousand times, until Svelte threw
    // effect_update_depth_exceeded on every sign-out (FT-2010)
    const auth = status.auth;
    untrack(() => {
      if (auth === 'signed_out') {
        wasOut = true;
        clearCategories();
        void clearSignedOut();
        wipeMarks(false);
      } else if (auth === 'signed_in' && wasOut) {
        wasOut = false;
        void clearIndex().then(() => syncIndex());
        void clearKept();
      }
    });
  });

  // Light as status (FT-263): while signed in, the tab icon, the tab title and
  // the status-bar tint follow what Home's own routes say. The ask lives here so
  // it works on every screen, not only on Home.
  $effect(() => {
    if (!signedIn) return;
    return startLight();
  });
  /** The tab's name for where this is: a record's id, else the screen's words. Home is just FlynnOS. */
  const place = $derived.by(() => {
    if (route.view === 'item') return route.id ?? 'Not found';
    if (route.view === 'home') return '';
    const d = screenOf(route.view);
    return MENU.find((e) => e.key === litKey() && e.screen === route.view)?.label ?? d?.label ?? d?.title ?? 'Not found';
  });
  $effect(() => {
    if (!signedIn) return;
    return paintChrome(lightNow(), place, noticeCount());
  });
  // a cleared row whose trouble is gone is forgotten on every new answer, with
  // the list open or not, so the same trouble next time is listed again
  $effect(() => {
    if (signedIn && light.health && light.digest && !light.failed) prune(notices());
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

  // marks kept on this device (unsent changes) are sent even when GEM is not open
  $effect(() => {
    if (signedIn) untrack(sendKeptMarks);
  });

  // "Show me" (FT-283): which tab of this device follows, and the pause, while
  // signed in. Its marker is the pointer in the top bar (FollowMark.svelte).
  $effect(() => {
    if (!signedIn) return;
    return untrack(startFollow);
  });

  // The change stream runs only for a signed-in person; each notice is a cue
  // to refetch what the page shows (no view fetches data yet).
  $effect(() => {
    if (!signedIn) return;
    const disconnect = connectEvents({
      changed: (n) => {
        status.lastSeq = n.seq;
        void syncIndex();
        void refreshNeeds();
        markHook.ledger?.();
      },
      resync: (n) => {
        status.lastSeq = n.seq;
        void syncIndex();
        void refreshNeeds();
        markHook.ledger?.();
      },
      opened: (again) => {
        boot.stream = 'open';
        status.reach = 'up';
        reconnecting = false;
        // approvals and the item copy may have moved while it was away
        if (again) {
          void syncIndex();
          void refreshNeeds();
        }
      },
      closed: () => {
        boot.stream = 'closed';
        reconnecting = true;
        // not reachable until something answers (the check below may)
        status.reach = 'down';
        // a real 401 goes to sign-in; anything else keeps the app as it is
        void checkSession();
      },
      // "Show me" (FT-283): follow.svelte.ts decides whether this tab moves
      show: onShow,
    });
    return () => {
      reconnecting = false;
      disconnect();
    };
  });

  // The waiting approvals (FT-318), asked when signed in and whenever the app
  // comes back to the front (the stream may have slept). They show as
  // Notifications rows and count in the bell's bubble (FT-541 audit: no banner).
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
  {#if open && Page}
    <Page />
  {:else}
    <SignIn />
  {/if}
{:else}
  <a class="skip" href="#main">Skip to content</a>
  <!-- the shell (FT-541): the side menu, then the screen under its top bar -->
  <Sidebar />
  <div class="notices">
    {#if reconnecting}
      <div class="notice" role="status">
        <span>Reconnecting to the server</span>
      </div>
    {/if}
  </div>
  <div class="frame" class:rail={isRail()} class:full={shell.layout === 'hidden'}>
    <TopBar />
    <!-- its own row, not floating: it must cover no control -->
    {#if updateReady() && putAside !== String(status.webBuild)}
      <div class="notice update" role="status">
        <span>Update ready</span>
        <button class="btn btn-primary" type="button" onclick={() => void applyUpdate()}>Reload</button>
        <button class="btn btn-quiet" type="button" onclick={() => (putAside = String(status.webBuild))}>Later</button>
      </div>
    {/if}
    <main id="main" class="content">
      {#if Page}
        <!-- a show, or Back or Forward across one, redraws the screens that read their address once;
             so does another menu entry on the same screen (Tickets, then Codex), by a click or Back and Forward -->
        {#key pageKey}<Page />{/key}
      {:else if failedPage}
        <div class="lost" role="alert">
          <h1>Could not load this screen</h1>
          <p>Reload to try again.</p>
          <p><button class="btn btn-primary" type="button" onclick={() => void applyUpdate()}>Reload</button></p>
        </div>
      {:else if !loadingPage}
        <div class="lost">
          <h1>Not found</h1>
          <p>There is no page here. <a href={hrefFor('home')} onclick={(e) => linkClick(e, 'home')}>Go Home</a></p>
        </div>
      {/if}
    </main>
  </div>
  <Sheet open={sheet !== null} title={sheetTitle} onclose={closeSheet}>
    {#if sheet}<Details which={sheet} />{/if}
  </Sheet>
  <Palette />
  <CaptureDialog />
{/if}

<style>
  .frame {
    min-height: 100dvh;
    display: flex;
    flex-direction: column;
  }

  .content {
    flex: 1;
    /* the faint grid sits behind every screen's content area (the same look as before:
       two 1 px lines, 40 px squares); solid panels and rows draw over it */
    background-image:
      linear-gradient(var(--grid-line) 1px, transparent 1px),
      linear-gradient(90deg, var(--grid-line) 1px, transparent 1px);
    background-size: 40px 40px;
    padding: var(--sp-3) var(--sp-4) calc(var(--safe-b) + var(--sp-5));
  }

  .notices {
    position: fixed;
    z-index: 30;
    top: calc(var(--safe-t) + var(--top-h) + var(--sp-2));
    left: 50%;
    transform: translateX(-50%);
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--sp-2);
    width: max-content;
    max-width: 100%;
  }

  .notice {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-2) var(--sp-4);
    border-radius: var(--radius);
    border: 1px solid var(--line-strong);
    background: var(--ink-3);
  }

  .update {
    justify-content: center;
    padding-right: var(--sp-2);
    border-color: var(--live);
    border-width: 0 0 1px;
    border-radius: 0;
  }

  .lost {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  /* a big screen: the page sits beside the docked side menu, open or a rail */
  @media (min-width: 870px) {
    .frame {
      margin-left: var(--side-open);
    }

    .frame.rail {
      margin-left: var(--side-rail);
    }

    /* Profile: hidden, the menu is a drawer on every screen size */
    .frame.full {
      margin-left: 0;
    }

    .content {
      padding: var(--sp-5) var(--sp-6) var(--sp-6);
    }
  }
</style>
