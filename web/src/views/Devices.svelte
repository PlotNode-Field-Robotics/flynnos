<script lang="ts">
  // Devices: Flynn's own machines, read only, as large tiles in groups
  // (FT-869): waiting for his yes, machines, screens. The list comes at once from
  // /api/v1/devices; up or off is only what the service's own look found (it
  // never asks a device when this page loads). A device not looked at yet says
  // "Checking" and the page asks again a few times to fill it in; after that it
  // says "Not checked yet", never a guess. Off is normal (a tablet asleep, a Pi
  // in its case) and is drawn calmly. A device that waits for Flynn's yes stands
  // out and says what to do. Text is only text; notes use the safe markdown.
  import { onMount } from 'svelte';
  import DeviceIcon from '../lib/DeviceIcon.svelte';
  import Icon from '../lib/Icon.svelte';
  import Markdown from '../lib/Markdown.svelte';
  import NotesAbout from '../lib/NotesAbout.svelte';
  import { ApiFailure, Unconfirmed } from '../lib/api';
  import { PlanDiffers, sayError } from '../lib/auth';
  import { approveDevice, deviceKind, devicesSummary, getDevices, type Device, type DeviceJob, type DevicesResponse, type ReadyDevice, type WaitingDevice } from '../lib/devices';
  import { ago } from '../lib/greeting';
  import { itemHref, navigateHref, openItem, route } from '../lib/router.svelte';
  import { status } from '../lib/status.svelte';

  let data = $state<DevicesResponse | null>(null);
  let failed = $state(false);
  let now = $state(Date.now());
  let fills = 0;

  const when = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

  let seq = 0;
  async function load() {
    const mine = ++seq;
    try {
      const d = await getDevices();
      if (mine !== seq) return;
      data = d;
      failed = false;
    } catch {
      // a 401 already sent the person to sign-in (api.ts); anything else is shown
      if (mine === seq) failed = true;
    }
  }

  // a device not looked at yet: ask again soon, a few times, to fill it in
  const unlooked = $derived(!!data?.reach && data.devices.some((d) => d.state === 'ready' && d.reach !== 'screen' && d.up === null && d.checked_ms === null));
  $effect(() => {
    if (!unlooked || fills >= 6) return;
    const t = setTimeout(() => {
      fills += 1;
      void load();
    }, 4000);
    return () => clearTimeout(t);
  });
  const giveUp = $derived(unlooked && fills >= 6);

  onMount(() => {
    void load();
    const tick = setInterval(() => {
      now = Date.now();
      if (document.visibilityState === 'visible') {
        fills = 0;
        void load();
      }
    }, 60_000);
    const onVisible = () => {
      if (document.visibilityState !== 'visible') return;
      now = Date.now();
      void load();
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      clearInterval(tick);
      document.removeEventListener('visibilitychange', onVisible);
    };
  });

  $effect(() => {
    const s = status.lastSeq;
    if (s === null) return;
    const t = setTimeout(() => void load(), 800);
    return () => clearTimeout(t);
  });

  const openId = $derived(new URLSearchParams(route.search).get('d'));
  const open = $derived(data?.devices.find((d) => d.id === openId) ?? null);
  const href = (id: string) => `/devices?d=${encodeURIComponent(id)}`;
  const age = (ms: number) => ago((now - ms) / 1000);
  /** The same, short enough for a tile's facts row: "3 min ago", "2 h ago", "4 days ago". */
  function short(ms: number): string {
    const s = Math.max(0, Math.round((now - ms) / 1000));
    if (s < 45) return 'just now';
    const m = Math.round(s / 60);
    if (m < 60) return `${m} min ago`;
    const h = Math.round(m / 60);
    if (h < 48) return `${h} h ago`;
    return `${Math.round(h / 24)} days ago`;
  }

  function pick(e: MouseEvent, id: string) {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    done = null;
    // opened from the tiles: that step is where closing goes back to
    if (!openId) listStep = route.n;
    navigateHref(href(id), 'devices');
  }

  /** The history step that showed the tiles with nothing open, once a tile was pressed here. */
  let listStep: number | null = null;

  /**
   * Back to the tiles. Going back in history (not a new step) keeps the
   * browser's Back from reopening the device just closed. An address opened
   * straight on a device has no such step behind it.
   */
  function closeDevice() {
    if (listStep !== null && route.n > listStep) history.go(listStep - route.n);
    else navigateHref('/devices', 'devices');
  }

  function back(e: MouseEvent) {
    e.preventDefault();
    closeDevice();
  }

  type How = { word: string; key: 'up' | 'off' | 'down' | 'checking' | 'unknown' };
  function how(d: ReadyDevice): How {
    if (d.up === true) return { word: 'Up', key: 'up' };
    if (d.up === false) return d.down ? { word: 'Down', key: 'down' } : { word: 'Off', key: 'off' };
    // looked at, but too long ago to say anything about now
    if (d.checked_ms !== null) return { word: 'Unknown', key: 'unknown' };
    if (!data?.reach || giveUp) return { word: 'Not checked yet', key: 'unknown' };
    return { word: 'Checking', key: 'checking' };
  }

  // Approve: one waiting device at a time, behind a fresh passkey check
  let choice = $state<'same' | 'other' | null>(null);
  let working = $state(false);
  /** Said above the list after a yes, whatever the pane shows now. */
  let done = $state<string | null>(null);
  let note = $state<{ text: string } | null>(null);
  $effect(() => {
    // a different device: start the question again
    void openId;
    choice = null;
    note = null;
  });

  // the same rule as the server, on the cleaned names it sends: edges
  // trimmed, ASCII letters in any case
  const key = (name: string) => name.trim().replace(/[A-Z]/g, (c) => c.toLowerCase());
  const sameName = (w: WaitingDevice): ReadyDevice | null => {
    const n = key(w.says_about_itself.name);
    if (!n) return null;
    return (data?.devices.find((d) => d.state === 'ready' && key(d.name) === n) as ReadyDevice | undefined) ?? null;
  };
  /** The server takes "set up again" only when both are reached the same way. */
  const sameReach = (w: WaitingDevice, d: ReadyDevice) => (w.says_about_itself.reach ?? 'ssh') === (d.reach ?? 'ssh');
  /** Other waiting devices called the same: the server will not take either until one is renamed. */
  const twins = (w: WaitingDevice): WaitingDevice[] => {
    const n = key(w.says_about_itself.name);
    if (!n) return [];
    return (data?.devices ?? []).filter((d): d is WaitingDevice => d.state === 'waiting' && d.id !== w.id && key(d.says_about_itself.name) === n);
  };
  /** The fingerprint sets differ at all: one more, or one fewer, is a difference. */
  const printsDiffer = (a: string[], b: string[]) => a.length !== b.length || a.some((f) => !b.includes(f)) || b.some((f) => !a.includes(f));

  function sayApprove(e: unknown): string {
    if (e instanceof PlanDiffers || (e instanceof ApiFailure && (e.code === 'conflict' || e.status === 409 || e.status === 404))) {
      return 'It changed while you looked, or it is no longer waiting. Nothing changed. Look again.';
    }
    if (e instanceof Unconfirmed) return 'No clear answer came back, so it is not known if this worked. Look at the list before you try again.';
    return sayError(e);
  }

  async function approve(w: WaitingDevice, older?: ReadyDevice) {
    if (working) return;
    working = true;
    note = null;
    done = null;
    try {
      await approveDevice(w, older);
      await load();
      // the older record stays when a device was set up again: show that one
      if (older) navigateHref(href(older.id), 'devices');
      done =
        w.says_about_itself.reach === 'screen'
          ? `Approved. Claude can now show things on ${label(w) || w.id}.`
          : `Approved. Claude can now run commands on ${label(w) || w.id}.`;
    } catch (e) {
      note = { text: sayApprove(e) };
      // it changed: show the new facts before anything is asked again
      if (e instanceof PlanDiffers || (e instanceof ApiFailure && e.status !== 401 && e.status !== 429)) await load();
    } finally {
      working = false;
    }
  }

  // the groups and the filter
  type Show = 'all' | 'up' | 'off' | 'down' | 'screens';
  let show = $state<Show>('all');
  const ready = $derived((data?.devices ?? []).filter((d): d is ReadyDevice => d.state === 'ready'));
  const waiting = $derived((data?.devices ?? []).filter((d): d is WaitingDevice => d.state === 'waiting'));
  const machines = $derived(ready.filter((d) => d.reach !== 'screen'));
  const screens = $derived(ready.filter((d) => d.reach === 'screen'));
  const upCount = $derived(machines.filter((d) => how(d).key === 'up').length);
  const offCount = $derived(machines.filter((d) => how(d).key === 'off').length);
  const downCount = $derived(machines.filter((d) => how(d).key === 'down').length);
  const shownMachines = $derived(show === 'all' ? machines : show === 'up' || show === 'off' || show === 'down' ? machines.filter((d) => how(d).key === show) : []);
  const filters = $derived<{ key: Show; word: string; n: number }[]>([
    { key: 'all', word: 'All', n: data?.devices.length ?? 0 },
    { key: 'up', word: 'Up', n: upCount },
    { key: 'off', word: 'Off', n: offCount },
    // only when something is down (FT-1798)
    ...(downCount || show === 'down' ? [{ key: 'down' as const, word: 'Down', n: downCount }] : []),
    { key: 'screens', word: 'Screens', n: screens.length },
  ]);
  const summary = $derived(devicesSummary(data?.devices ?? []));

  /** What a waiting device says it is, in one line; none of it checked. */
  function says(w: WaitingDevice): string {
    const s = w.says_about_itself;
    const what = [s.job, s.system && `on ${s.system}`].filter(Boolean).join(' ');
    return what ? `It says it is: ${what}.` : 'It says nothing about what it is.';
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === 'Escape' && open && !e.defaultPrevented) closeDevice();
  }

  const label = (d: Device) => (d.state === 'waiting' ? d.says_about_itself.name || d.id : d.name);
  const result = (j: DeviceJob) =>
    j.ok === true ? 'worked' : j.ok === false ? (j.summary ?? 'did not work') : j.state === 'running' ? 'still running' : (j.summary ?? j.state);
</script>

{#snippet chip(d: Device)}
  {#if d.state === 'waiting'}
    <span class="chip waiting" data-how="waiting"><span class="mark" aria-hidden="true"></span>Waiting for your yes</span>
  {:else if d.reach === 'screen'}
    <span class="chip screen" data-how="screen"><span class="mark" aria-hidden="true"></span>Screen</span>
  {:else}
    {@const h = how(d)}
    <span class="chip {h.key}" data-how={h.key}><span class="mark" aria-hidden="true"></span>{h.word}</span>
  {/if}
{/snippet}

{#snippet tile(d: ReadyDevice)}
  {@const h = d.reach === 'screen' ? 'screen' : how(d).key}
  <li data-device={d.id}>
    <a class="tile" data-look={h} class:current={d.id === openId} href={href(d.id)} onclick={(e) => pick(e, d.id)} aria-current={d.id === openId ? 'true' : undefined}>
      <span class="art"><DeviceIcon kind={deviceKind(d)} /></span>
      <span class="body">
        <span class="line">
          <span class="name">{d.name || d.id}</span>
          {@render chip(d)}
        </span>
        <span class="job">{d.job || 'No job written down'}</span>
        <dl class="tfacts">
          {#if d.reach === 'screen'}
            {#if d.last_used_ms !== null}<div><dt>Last used</dt><dd>{short(d.last_used_ms)}</dd></div>{/if}
            <div><dt>Commands</dt><dd>None</dd></div>
            <div class="reach"><dt>Reach</dt><dd>Screen</dd></div>
          {:else}
            {#if d.checked_ms === null}
              <div><dt>Seen</dt><dd>Not yet</dd></div>
            {:else if d.up === true}
              <div><dt>Seen</dt><dd>{short(d.checked_ms)}</dd></div>
            {:else}
              <!-- only the look is known, not when it last answered -->
              <div><dt>Looked</dt><dd>{short(d.checked_ms)}{d.up === false ? `: ${d.down ? 'down' : 'off'}` : ''}</dd></div>
            {/if}
            <div><dt>Last used</dt><dd>{d.last_used_ms !== null ? short(d.last_used_ms) : 'Nothing run'}</dd></div>
            <div class="reach"><dt>Reach</dt><dd>SSH</dd></div>
            {#if d.always_on}<div><dt>Always on</dt><dd>Yes</dd></div>{/if}
          {/if}
        </dl>
        <span class="sys"><span>{d.system || 'No system written down'}</span><span class="id">{d.id}</span></span>
      </span>
    </a>
  </li>
{/snippet}

<svelte:window onkeydown={onKey} />

<div class="page">
  {#if !data}
    <h1>Devices</h1>
    {#if failed}
      <p class="problem" role="alert">Cannot load your devices. Check the connection; this page tries again by itself.</p>
    {:else}
      <p class="hint" role="status">Loading</p>
    {/if}
  {:else}
    <div class="split" class:has-open={open !== null} data-stale={failed ? 'true' : 'false'}>
      <div class="board">
        <div class="headrow">
          <div class="title">
            <h1>Devices</h1>
            <p class="hint" data-testid="asof" data-stale={failed ? 'true' : 'false'}>
              {#if data.devices.length}<span data-testid="counts">{summary}.</span>{/if}
              <span title={when.format(new Date(data.at_ms))}>Read from the server {age(data.at_ms)}.</span>
              {#if failed}<strong class="stale">Stale: cannot refresh. This is the last answer.</strong>{/if}
              {#if !data.reach}Up or off is not known: this service has no way to reach devices.{/if}
            </p>
          </div>
          {#if data.devices.length}
            <div class="filters" role="group" aria-label="Show">
              {#each filters as f (f.key)}
                <button type="button" aria-pressed={show === f.key} onclick={() => (show = f.key)}>{f.word}<span class="n">{f.n}</span></button>
              {/each}
            </div>
          {/if}
        </div>

        {#if done}<p class="ok" role="status" data-testid="approved">{done}</p>{/if}

        {#if data.devices.length === 0}
          <p class="quiet" data-testid="empty">
            No devices yet. To add one, ask Claude in a chat for the setup line, run it once on the device, then approve it here. <a href="/help?p=guide/add_a_device">How to add a device</a>
          </p>
        {:else}
          <div class="groups" data-testid="list">
            {#if show === 'all' && waiting.length}
              <section class="group" aria-labelledby="g-wait">
                <h2 id="g-wait">Waiting for your yes <span class="n">{waiting.length}</span></h2>
                <ul class="grid one">
                  {#each waiting as w (w.id)}
                    <li data-device={w.id}>
                      <div class="tile waits" class:current={w.id === openId}>
                        <span class="art"><DeviceIcon kind={deviceKind(w)} /></span>
                        <span class="body">
                          <span class="line start">
                            <span class="name">{label(w)}</span>
                            {@render chip(w)}
                          </span>
                          <span class="said">New device. {says(w)} Nobody has checked it yet. Asked to join {age(w.asked_ms)}.</span>
                          <a class="said" href={href(w.id)} onclick={(e) => pick(e, w.id)}>See what it says about itself</a>
                        </span>
                        <span class="act">
                          <a class="go" href={href(w.id)} onclick={(e) => pick(e, w.id)} data-testid="tile-approve"><Icon name="lock" /> Approve</a>
                          <small>Only you: Face ID or Touch ID</small>
                        </span>
                      </div>
                    </li>
                  {/each}
                </ul>
              </section>
            {/if}
            {#if shownMachines.length}
              <section class="group" aria-labelledby="g-machines">
                <h2 id="g-machines">Machines <span class="n">{shownMachines.length}</span></h2>
                <ul class="grid">
                  {#each shownMachines as d (d.id)}{@render tile(d)}{/each}
                </ul>
              </section>
            {/if}
            {#if (show === 'all' || show === 'screens') && screens.length}
              <section class="group" aria-labelledby="g-screens">
                <h2 id="g-screens">Screens <span class="n">{screens.length}</span></h2>
                <ul class="grid">
                  {#each screens as d (d.id)}{@render tile(d)}{/each}
                </ul>
              </section>
            {/if}
            {#if show !== 'all' && !shownMachines.length && !(show === 'screens' && screens.length)}
              <p class="quiet" data-testid="none-shown">None right now.</p>
            {/if}
            {#if openId && !open}
              <p class="quiet" role="status" data-testid="no-device">There is no device {openId}.</p>
            {/if}
          </div>
        {/if}
      </div>

      {#if open}
        <a class="scrim" href="/devices" onclick={back} tabindex="-1" aria-hidden="true"></a>
        <section class="pane" aria-label="Open device" data-testid="pane">
          <a class="back" href="/devices" onclick={back}><Icon name="back" /> Back to devices</a>
          <div class="phead">
            <span class="art small"><DeviceIcon kind={deviceKind(open)} size={40} /></span>
            <div>
              <h2>{label(open)} <span class="mono">{open.id}</span></h2>
              {@render chip(open)}
            </div>
          </div>

            {#if open.state === 'waiting'}
              {@const s = open.says_about_itself}
              <div class="alert" role="note" data-testid="waiting">
                <p><strong>This device is new and waits for your yes.</strong></p>
                {#if s.reach === 'screen'}
                  <p>
                    Nothing is shown on it until you say yes here: Claude cannot approve a screen for you. Everything below is what the screen wrote about itself; nobody has checked it.
                  </p>
                {:else}
                  <p>
                    Nothing can run on it until you say yes: here, or by telling Claude yes in a chat. Everything below is what the device wrote about itself; nobody has checked it.
                  </p>
                {/if}
              </div>
              <dl class="facts">
                <dt>Name</dt><dd>{s.name || 'none given'}</dd>
                <dt>For</dt><dd>{s.job || 'none given'}</dd>
                <dt>System</dt><dd>{s.system || 'none given'}</dd>
                <dt>Addresses</dt><dd>{s.addresses.join(', ') || 'none given'}</dd>
                {#if s.reach === 'screen'}
                  <dt>Kind</dt><dd data-testid="new-screen">A screen with the FlynnOS TV app</dd>
                  <dt>Home Assistant</dt><dd class="mono">{s.ha_entity || 'none given'}</dd>
                  <dt>TLS fingerprint</dt><dd class="mono" data-testid="new-pin">{s.screen_pin || 'none given'}</dd>
                {:else}
                  <dt>Login</dt><dd>{s.login || 'none given'}{s.port ? `, port ${s.port}` : ''}</dd>
                  <dt>SSH fingerprint</dt><dd class="mono" data-testid="new-print">{s.host_key_fingerprints.join(', ') || 'none given'}</dd>
                {/if}
                {#if s.tags.length}<dt>Tags</dt><dd>{s.tags.join(', ')}</dd>{/if}
              </dl>
              {#if s.notes}<p class="plain">{s.notes}</p>{/if}
              <p class="hint"><a href="/help?p=guide/add_a_device">How adding a device works</a></p>
              <p class="hint">Asked to join {age(open.asked_ms)}, {when.format(new Date(open.asked_ms))}.</p>
              {@const old = sameName(open)}
              <div class="approve" data-testid="approve">
                {#if s.reach === 'screen'}
                  <p>Approving lets Claude show pictures, documents, pages and videos on it. It runs no commands.</p>
                {:else}
                  <p>Approving lets Claude run commands on it with full admin rights.</p>
                {/if}
                {#if twins(open).length}
                  <p class="alert" role="note" data-testid="twins">
                    {twins(open).map((t) => t.id).join(', ')} is also waiting with the same name. FlynnOS will not approve either until one has another name. Ask Claude in a chat to rename one.
                  </p>
                {/if}
                {#if old && !sameReach(open, old)}
                  <p class="alert" role="note" data-testid="reach-differs">
                    {old.name} ({old.id}) is already on the list, reached another way ({old.reach === 'screen' ? 'a screen' : 'over SSH'}), so this is not it set up again. Ask Claude in a chat to rename one first.
                  </p>
                {:else if old}
                  <fieldset class="same">
                    <legend>A device called {old.name} ({old.id}) is already on the list.</legend>
                    <label><input type="radio" name="same" value="same" bind:group={choice} /> It is {old.name}, set up again</label>
                    <label><input type="radio" name="same" value="other" bind:group={choice} /> It is another device</label>
                  </fieldset>
                  {#if choice === 'same'}
                    {@const screen = s.reach === 'screen'}
                    {@const differs = !screen && printsDiffer(s.host_key_fingerprints, old.host_key_fingerprints)}
                    {@const pinDiffers = screen && (s.screen_pin ?? '') !== (old.screen_pin ?? '')}
                    <table class="compare" data-testid="compare">
                      <thead><tr><th></th><th>On the list ({old.id})</th><th>New ({open.id})</th></tr></thead>
                      <tbody>
                        <tr><th>Address</th><td>{old.addresses.join(', ') || 'none'}</td><td>{s.addresses.join(', ') || 'none'}</td></tr>
                        {#if screen}
                          <tr><th>Kind</th><td>Screen</td><td>Screen</td></tr>
                          <tr><th>Home Assistant</th><td class="mono">{old.ha_entity || 'none'}</td><td class="mono">{s.ha_entity || 'none'}</td></tr>
                          <tr><th>System</th><td>{old.system || 'none'}</td><td>{s.system || 'none'}</td></tr>
                          <tr><th>TLS fingerprint</th><td class="mono">{old.screen_pin || 'none'}</td><td class="mono">{s.screen_pin || 'none'}</td></tr>
                        {:else}
                          <tr><th>Login</th><td>{old.login}</td><td>{s.login || 'none'}</td></tr>
                          <tr><th>Port</th><td>{old.port}</td><td>{s.port ?? 'none'}</td></tr>
                          <tr><th>System</th><td>{old.system || 'none'}</td><td>{s.system || 'none'}</td></tr>
                          <tr><th>Fingerprint</th><td class="mono">{old.host_key_fingerprints.join(', ') || 'none'}</td><td class="mono">{s.host_key_fingerprints.join(', ') || 'none'}</td></tr>
                        {/if}
                      </tbody>
                    </table>
                    {#if pinDiffers}
                      <p class="alert" role="note" data-testid="pin-differs">
                        The TLS fingerprints are not the same. That is normal after the TV app was reinstalled or its data cleared. If not, this may be another screen pretending to be this one.
                      </p>
                    {/if}
                    {#if differs}
                      <p class="alert" role="note" data-testid="print-differs">
                        The SSH fingerprints are not the same set. That is normal after a wipe. If you did not wipe it, this may be another machine pretending to be this one.
                      </p>
                    {/if}
                  {/if}
                  {#if choice === 'other'}
                    <p class="quiet" data-testid="rename">Give it another name first, then approve it. Ask Claude in a chat to rename it.</p>
                  {/if}
                {/if}
                <button
                  type="button"
                  class="go"
                  disabled={working || (old !== null && (!sameReach(open, old) || choice !== 'same'))}
                  onclick={() => approve(open, old && choice === 'same' ? old : undefined)}
                >
                  {working ? 'Waiting for your passkey' : 'Approve'}
                </button>
                {#if note}<p class="problem" role="alert" data-testid="approve-note">{note.text}</p>{/if}
              </div>
            {:else}
              <dl class="facts">
                <dt>For</dt><dd>{open.job || 'not written down'}</dd>
                <dt>System</dt><dd>{open.system || 'not written down'}</dd>
                {#if open.reach !== 'screen'}
                  <dt>Always on</dt>
                  <dd data-testid="always-on">{open.always_on ? 'Yes: silence means down' : 'No: silence means off'}</dd>
                  <dt>{open.up === true ? 'Seen' : 'Looked'}</dt>
                  <dd>
                    {#if open.up !== null && open.checked_ms !== null}{open.login_silent ? 'A watched address answered, the login did not,' : open.up ? 'Answered' : 'Did not answer'} {age(open.checked_ms)}{:else if open.checked_ms !== null}{age(open.checked_ms)}, too long ago to say if it is up{:else}Not looked at yet{/if}
                  </dd>
                {/if}
                <dt>Last used</dt>
                <dd data-testid="last-used">{open.last_used_ms !== null ? age(open.last_used_ms) : 'Nothing has been run on it'}</dd>
                {#if open.asset}
                  {@const a = open.asset}
                  <dt>Asset</dt>
                  <dd data-testid="asset"><a href={itemHref(a.id)} onclick={(e) => openItem(e, a.id)}><span class="mono">{a.id}</span>{a.title ? ` ${a.title}` : ''}</a>{a.closed ? ' (closed)' : ''}</dd>
                {/if}
                <dt>Codex page</dt>
                <dd data-testid="codex">
                  {#if open.codex?.length}
                    {#each open.codex as c, i (c.id)}{i ? ', ' : ''}<a href={itemHref(c.id)} onclick={(e) => openItem(e, c.id)}><span class="mono">{c.id}</span>{c.title ? ` ${c.title}` : ''}</a>{/each}
                  {:else}
                    No Codex page yet
                  {/if}
                </dd>
              </dl>

              <h3>Ways in</h3>
              {#if open.reach === 'screen'}
                <p class="quiet" data-testid="screen">A screen with the FlynnOS TV app: Claude shows things on it, and it runs no commands.</p>
                <ul class="ways" data-testid="ways">
                  {#each open.addresses as a (a)}
                    <li class="mono">{a}</li>
                  {:else}
                    <li class="quiet">No address written down.</li>
                  {/each}
                  {#if open.ha_entity}<li class="mono">Home Assistant {open.ha_entity}</li>{/if}
                  {#if open.screen_pin}<li class="mono">TLS {open.screen_pin}</li>{/if}
                </ul>
              {:else if open.addresses.length === 0}
                <p class="quiet">No address written down.</p>
              {:else}
                <ul class="ways" data-testid="ways">
                  {#each open.addresses as a (a)}
                    <li class="mono">{open.login}@{a}{open.port === 22 ? '' : `:${open.port}`}</li>
                  {/each}
                </ul>
              {/if}

              <h3>Notes</h3>
              {#if open.notes}
                <div class="notes" data-testid="notes"><Markdown source={open.notes} /></div>
              {:else}
                <p class="quiet">No notes.</p>
              {/if}

              <!-- notes (NT-n) about this device, the same section a ticket has (FT-865) -->
              {#key open.id}<NotesAbout id={open.id} title="Notes about this device" level={3} />{/key}

              <h3>Recent commands</h3>
              {#if open.jobs.length === 0}
                <p class="quiet" data-testid="no-jobs">Nothing has been run on it.</p>
              {:else}
                <ul class="jobs" data-testid="jobs">
                  {#each open.jobs as j (j.job)}
                    <li data-job={j.job}>
                      <span class="what"><span class="mono">{j.job}</span> {j.why || 'No reason given'}</span>
                      <span class="meta">{j.by}, {age(j.at_ms)}, <span class:bad={j.ok === false}>{result(j)}</span></span>
                      <details>
                        <summary>Command</summary>
                        <pre class="mono">{j.command}</pre>
                      </details>
                    </li>
                  {/each}
                </ul>
              {/if}
            {/if}
        </section>
      {/if}
    </div>
  {/if}
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    max-width: 1400px;
    container-type: inline-size;
  }

  .board,
  .groups,
  .group {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    min-width: 0;
  }

  .group {
    gap: var(--sp-3);
  }

  .hint,
  .quiet {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .problem,
  .stale {
    color: var(--needs);
    font-size: var(--fs-s);
  }

  h1 {
    margin: 0;
  }

  .headrow {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-3);
  }

  .title {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .filters {
    display: flex;
    gap: var(--sp-1);
    padding: 3px;
    border-radius: var(--radius-s);
    background: var(--ink-2);
    border: 1px solid var(--line);
  }

  .filters button {
    min-height: 38px;
    padding: 0 var(--sp-3);
    border: 0;
    border-radius: calc(var(--radius-s) - 3px);
    background: transparent;
    color: var(--text-dim);
    font: inherit;
    font-size: var(--fs-s);
    font-weight: 600;
    cursor: pointer;
  }

  .filters button:hover {
    color: var(--text);
  }

  .filters button[aria-pressed='true'] {
    background: var(--live-soft);
    color: var(--live);
  }

  .filters .n {
    font-weight: 500;
    opacity: 0.8;
    margin-left: 4px;
  }

  .group h2 {
    display: flex;
    align-items: baseline;
    gap: var(--sp-2);
    margin: 0;
    font-size: var(--fs-xs);
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-faint);
  }

  .group h2 .n {
    font-weight: 500;
    letter-spacing: 0;
  }

  /* the tiles: 1 across on a phone, 2 on a tablet, 3 on a desktop */
  .grid {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--sp-2);
  }

  @container (min-width: 640px) {
    .grid {
      grid-template-columns: repeat(2, minmax(0, 1fr));
      gap: var(--sp-4);
    }
  }

  @container (min-width: 1000px) {
    .grid {
      grid-template-columns: repeat(3, minmax(0, 1fr));
    }
  }

  .grid.one {
    grid-template-columns: minmax(0, 1fr);
  }

  .grid > li {
    display: flex;
    min-width: 0;
  }

  .tile {
    flex: 1;
    display: grid;
    grid-template-columns: 76px minmax(0, 1fr);
    border-radius: var(--radius);
    background: var(--ink-2);
    border: 1px solid var(--line);
    color: inherit;
    text-decoration: none;
    overflow: hidden;
    min-width: 0;
  }

  a.tile:hover,
  .tile.current {
    background: var(--ink-3);
    border-color: var(--line-strong);
  }

  .art {
    display: grid;
    place-items: center;
    background: var(--ink-3);
    border-right: 1px solid var(--line);
    color: var(--text);
  }

  .art :global(svg) {
    width: 40px;
    height: 40px;
  }

  .body {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: var(--sp-3);
    min-width: 0;
  }

  .line {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 6px var(--sp-2);
  }

  .line.start {
    justify-content: flex-start;
  }

  .name {
    font-size: 1.125rem;
    font-weight: 650;
    letter-spacing: -0.015em;
    line-height: 1.2;
    overflow-wrap: anywhere;
  }

  .job {
    color: var(--text-dim);
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }

  .tfacts {
    margin: auto 0 0;
    padding-top: var(--sp-2);
    border-top: 1px solid var(--line);
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--sp-2);
  }

  .tfacts div {
    min-width: 0;
  }

  .tfacts dt {
    color: var(--text-faint);
    font-size: var(--fs-xs);
  }

  .tfacts dd {
    margin: 0;
    font-size: var(--fs-s);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .tfacts .reach,
  .sys .id {
    display: none;
  }

  .sys {
    display: flex;
    justify-content: space-between;
    gap: var(--sp-2);
    color: var(--text-faint);
    font-size: var(--fs-xs);
  }

  .sys .id {
    font-family: var(--font-mono);
    white-space: nowrap;
  }

  @container (min-width: 640px) {
    .tile {
      grid-template-columns: 112px minmax(0, 1fr);
      min-height: 196px;
    }

    .art :global(svg) {
      width: 60px;
      height: 60px;
    }

    .body {
      padding: var(--sp-4);
      gap: 6px;
    }

    .name {
      font-size: 1.375rem;
    }

    .tfacts {
      padding-top: var(--sp-3);
      grid-template-columns: repeat(3, minmax(0, 1fr));
    }

    .tfacts .reach,
    .sys .id {
      display: block;
    }
  }

  /* off is normal: dimmed and quiet, never the colour of a fault */
  .tile[data-look='off'] .art {
    color: var(--text-faint);
    background: color-mix(in srgb, var(--ink-3) 50%, transparent);
  }

  .tile[data-look='off'] .name,
  .tile[data-look='off'] .tfacts dd {
    color: var(--text-dim);
  }

  /* waiting: its own band at the top */
  .tile.waits {
    border-color: var(--needs);
    background: var(--needs-soft);
    min-height: 0;
  }

  .tile.waits .art {
    color: var(--needs);
    background: color-mix(in srgb, var(--needs) 8%, transparent);
    border-right-color: color-mix(in srgb, var(--needs) 40%, transparent);
  }

  .said {
    color: var(--text-dim);
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }

  a.said {
    color: var(--live);
    align-self: flex-start;
  }

  .act {
    grid-column: 1 / -1;
    display: flex;
    flex-direction: column;
    align-items: stretch;
    gap: 4px;
    padding: 0 var(--sp-3) var(--sp-3);
  }

  .act small {
    color: var(--text-dim);
    font-size: var(--fs-xs);
    text-align: center;
  }

  @container (min-width: 640px) {
    .tile.waits {
      grid-template-columns: 112px minmax(0, 1fr) auto;
    }

    .act {
      grid-column: auto;
      justify-content: center;
      align-items: flex-end;
      padding: var(--sp-4);
    }
  }

  .go {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: var(--sp-2);
    min-height: 44px;
    padding: 0 var(--sp-5);
    border-radius: var(--radius-s);
    border: 1px solid var(--live);
    background: var(--live);
    color: var(--on-live);
    font: inherit;
    font-weight: 600;
    text-decoration: none;
    cursor: pointer;
  }

  .go :global(svg) {
    width: 18px;
    height: 18px;
  }

  .go:disabled {
    opacity: 0.5;
    cursor: default;
  }

  /* status: a shape and a word, never colour alone */
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 2px var(--sp-2);
    border-radius: 999px;
    border: 1px solid var(--line-strong);
    font-size: var(--fs-s);
    font-weight: 600;
    white-space: nowrap;
    color: var(--text-dim);
    align-self: flex-start;
  }

  .chip .mark {
    flex: none;
    width: 9px;
    height: 9px;
    border-radius: 50%;
    box-sizing: border-box;
  }

  .chip.up {
    color: var(--up);
    border-color: var(--up);
    background: var(--up-soft);
  }

  .chip.up .mark {
    background: var(--up);
  }

  .chip.off .mark {
    border: 2px solid var(--text-faint);
  }

  .chip.down {
    color: var(--down);
    border-color: var(--down);
  }

  .chip.down .mark {
    border-radius: 1px;
    background: var(--down);
  }

  .chip.checking .mark {
    border: 2px dashed var(--text-faint);
  }

  .chip.unknown .mark {
    width: 9px;
    height: 2px;
    border-radius: 1px;
    background: var(--text-faint);
  }

  .chip.screen {
    color: var(--text);
  }

  .chip.screen .mark {
    width: 11px;
    height: 8px;
    border-radius: 2px;
    border: 2px solid var(--text-dim);
  }

  .chip.waiting {
    color: var(--needs);
    border-color: var(--needs);
    background: var(--needs-soft);
  }

  .chip.waiting .mark {
    border-radius: 1px;
    transform: rotate(45deg);
    background: var(--needs);
  }

  .ok {
    color: var(--up);
    font-size: var(--fs-s);
  }

  /* the open device: a full page with a way back on a phone, a sheet on the right on a wide screen */
  .split.has-open .board {
    display: none;
  }

  .scrim {
    display: none;
  }

  .pane {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    padding: var(--sp-4);
    border-radius: var(--radius);
    background: var(--ink-2);
    border: 1px solid var(--line);
    min-width: 0;
  }

  .phead {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
  }

  .phead > div {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    min-width: 0;
  }

  .art.small {
    flex: none;
    width: 64px;
    height: 64px;
    border-radius: var(--radius-s);
    border: 1px solid var(--line);
  }

  .back {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    min-height: 44px;
    align-self: flex-start;
    color: var(--live);
  }

  @media (min-width: 1000px) {
    .split.has-open .board {
      display: flex;
    }

    .scrim {
      display: block;
      position: fixed;
      inset: 0;
      z-index: 24;
      background: var(--scrim);
    }

    .pane {
      position: fixed;
      z-index: 25;
      inset: var(--sp-4) var(--sp-4) var(--sp-4) auto;
      width: min(560px, 46vw);
      overflow: auto;
      background: var(--glass-solid, var(--ink-2));
      border-color: var(--line-strong);
      box-shadow: 0 20px 60px rgb(0 0 0 / 0.45);
      animation: slide var(--t-med) var(--ease);
    }

    .back {
      min-height: 32px;
    }
  }

  @keyframes slide {
    from {
      transform: translateX(24px);
      opacity: 0;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .pane {
      animation: none;
    }
  }

  .alert {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    padding: var(--sp-3) var(--sp-4);
    border-radius: var(--radius-s);
    border: 1px solid var(--needs);
    background: var(--needs-soft);
  }

  .approve {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--sp-2);
  }

  .same {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    margin: 0;
    padding: var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
  }

  .same label {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 44px;
  }

  .compare {
    border-collapse: collapse;
    width: 100%;
    font-size: var(--fs-s);
  }

  .compare th,
  .compare td {
    text-align: left;
    vertical-align: top;
    padding: var(--sp-1) var(--sp-2);
    border-bottom: 1px solid var(--line);
    overflow-wrap: anywhere;
  }

  .compare tbody th {
    white-space: nowrap;
  }

  .facts {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr);
    gap: var(--sp-1) var(--sp-4);
    margin: 0;
  }

  .facts dt {
    color: var(--text-dim);
  }

  .facts dd {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .pane h2,
  h3 {
    margin: 0;
  }

  .pane h2 {
    font-size: 1.375rem;
    font-weight: 650;
    letter-spacing: -0.015em;
  }

  h3 {
    font-size: var(--fs-s);
    color: var(--text-dim);
    margin-top: var(--sp-2);
  }

  .plain {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .jobs,
  .ways {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
  }

  .jobs li {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: var(--sp-2) var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line);
  }

  .what {
    overflow-wrap: anywhere;
  }

  .meta {
    color: var(--text-dim);
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }

  .bad {
    color: var(--needs);
  }

  summary {
    min-height: 32px;
    cursor: pointer;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  pre {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    margin: var(--sp-1) 0 0;
  }

  .mono {
    font-family: var(--font-mono);
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }
</style>
