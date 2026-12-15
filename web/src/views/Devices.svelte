<script lang="ts">
  // Devices: Flynn's own machines, read only. The list comes at once from
  // /api/v1/devices; up or off is only what the service's own look found (it
  // never asks a device when this page loads). A device not looked at yet says
  // "Checking" and the page asks again a few times to fill it in; after that it
  // says "Not checked yet", never a guess. Off is normal (a tablet asleep, a Pi
  // in its case) and is drawn calmly. A device that waits for Flynn's yes stands
  // out and says what to do. Text is only text; notes use the safe markdown.
  import { onMount } from 'svelte';
  import Markdown from '../lib/Markdown.svelte';
  import { ApiFailure, Unconfirmed } from '../lib/api';
  import { PlanDiffers, sayError } from '../lib/auth';
  import { approveDevice, getDevices, type Device, type DeviceJob, type DevicesResponse, type ReadyDevice, type WaitingDevice } from '../lib/devices';
  import { ago } from '../lib/greeting';
  import { navigateHref, route } from '../lib/router.svelte';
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

  function pick(e: MouseEvent, id: string) {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    done = null;
    navigateHref(href(id), 'devices');
  }

  function back(e: MouseEvent) {
    e.preventDefault();
    navigateHref('/devices', 'devices');
  }

  type How = { word: string; key: 'up' | 'off' | 'checking' | 'unknown' };
  function how(d: ReadyDevice): How {
    if (d.up === true) return { word: 'Up', key: 'up' };
    if (d.up === false) return { word: 'Off', key: 'off' };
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

  const label = (d: Device) => (d.state === 'waiting' ? d.says_about_itself.name || d.id : d.name);
  const result = (j: DeviceJob) =>
    j.ok === true ? 'worked' : j.ok === false ? (j.summary ?? 'did not work') : j.state === 'running' ? 'still running' : (j.summary ?? j.state);
</script>

{#snippet chip(d: Device)}
  {#if d.state === 'waiting'}
    <span class="chip waiting" data-how="waiting">Waiting for your yes</span>
  {:else if d.reach === 'screen'}
    <span class="chip screen" data-how="screen">Screen</span>
  {:else}
    {@const h = how(d)}
    <span class="chip {h.key}" data-how={h.key}>{h.word}</span>
  {/if}
{/snippet}

<div class="page">
  <h1>Devices</h1>

  {#if !data}
    {#if failed}
      <p class="problem" role="alert">Cannot load your devices. Check the connection; this page tries again by itself.</p>
    {:else}
      <p class="hint" role="status">Loading</p>
    {/if}
  {:else}
    <p class="hint" data-testid="asof" data-stale={failed ? 'true' : 'false'}>
      Read from the server {age(data.at_ms)}, {when.format(new Date(data.at_ms))}.
      {#if failed}<strong class="stale">Stale: cannot refresh. This is the last answer.</strong>{/if}
      {#if !data.reach}Up or off is not known: this service has no way to reach devices.{/if}
    </p>

    {#if done}<p class="ok" role="status" data-testid="approved">{done}</p>{/if}

    {#if data.devices.length === 0}
      <p class="quiet" data-testid="empty">
        No devices yet. To add one, ask Claude in a chat for the setup line, run it once on the device, then approve it here. <a href="/help?p=guide/add_a_device">How to add a device</a>
      </p>
    {:else}
      <div class="split" class:has-open={open !== null} data-stale={failed ? 'true' : 'false'}>
        <ul class="rows" aria-label="Devices" data-testid="list">
          {#each data.devices as d (d.id)}
            <li data-device={d.id}>
              <a class="row" class:current={d.id === openId} class:waits={d.state === 'waiting'} href={href(d.id)} onclick={(e) => pick(e, d.id)} aria-current={d.id === openId ? 'true' : undefined}>
                <span class="line">
                  <span class="name">{label(d)}</span>
                  {@render chip(d)}
                </span>
                {#if d.state === 'waiting'}
                  <span class="meta">New device: it says this about itself and nobody has checked it.</span>
                {:else}
                  <span class="meta">{[d.job, d.system].filter(Boolean).join(' · ') || 'No job or system written down'}</span>
                {/if}
              </a>
            </li>
          {/each}
        </ul>

        <section class="pane" aria-label="Open device" data-testid="pane">
          {#if !open}
            <p class="quiet">Choose a device to see its notes, how to reach it and what was run on it.</p>
          {:else}
            <a class="back" href="/devices" onclick={back}>Back to devices</a>
            <h2>{label(open)} <span class="mono">{open.id}</span></h2>
            {@render chip(open)}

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
                  <dt>Seen</dt>
                  <dd>
                    {#if open.up !== null && open.checked_ms !== null}{open.up ? 'Answered' : 'Did not answer'} {age(open.checked_ms)}{:else if open.checked_ms !== null}Last seen {age(open.checked_ms)}, too long ago to say if it is up{:else}Not looked at yet{/if}
                  </dd>
                {/if}
                <dt>Last used</dt>
                <dd data-testid="last-used">{open.last_used_ms !== null ? age(open.last_used_ms) : 'Nothing has been run on it'}</dd>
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
          {/if}
        </section>
      </div>
    {/if}
  {/if}
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    max-width: 120ch;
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

  .split {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--sp-4);
    align-items: start;
  }

  /* narrow: the list, or the open device with a way back */
  .split.has-open .rows {
    display: none;
  }

  .split:not(.has-open) .pane {
    display: none;
  }

  @media (min-width: 1000px) {
    .split {
      grid-template-columns: minmax(280px, 380px) minmax(0, 1fr);
    }

    .split.has-open .rows,
    .split:not(.has-open) .pane {
      display: flex;
    }
  }

  .rows,
  .jobs,
  .ways {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
  }

  .row {
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 2px;
    min-height: 44px;
    padding: var(--sp-2) var(--sp-3);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    border: 1px solid var(--line);
    color: inherit;
    text-decoration: none;
  }

  .row:hover,
  .row.current {
    background: var(--ink-3);
  }

  .row.current {
    border-color: var(--line-strong);
  }

  .row.waits {
    border-color: var(--needs);
    background: var(--needs-soft);
  }

  .line {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--sp-2);
    overflow-wrap: anywhere;
  }

  .what {
    overflow-wrap: anywhere;
  }

  .name {
    font-weight: 600;
  }

  .meta {
    color: var(--text-dim);
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }

  .chip {
    padding: 2px var(--sp-2);
    border-radius: 999px;
    border: 1px solid var(--line-strong);
    font-size: var(--fs-s);
    white-space: nowrap;
    color: var(--text-dim);
    align-self: flex-start;
  }

  .chip.up {
    color: var(--up);
    border-color: var(--up);
  }

  /* off is normal: quiet, never the colour of a fault */
  .chip.off,
  .chip.checking,
  .chip.unknown {
    color: var(--text-dim);
  }

  .chip.screen {
    color: var(--ink-2, inherit);
  }
  .chip.waiting {
    color: var(--needs);
    border-color: var(--needs);
    background: var(--needs-soft);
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

  .back {
    display: inline-flex;
    align-items: center;
    min-height: 44px;
    color: var(--live);
  }

  @media (min-width: 1000px) {
    .back {
      display: none;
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

  .go {
    min-height: 44px;
    padding: 0 var(--sp-5);
    border-radius: var(--radius-s);
    border: 1px solid var(--live);
    background: var(--live);
    color: var(--on-live);
    font: inherit;
    font-weight: 600;
    cursor: pointer;
  }

  .go:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .ok {
    color: var(--up);
    font-size: var(--fs-s);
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

  h2,
  h3 {
    margin: 0;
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

  .jobs li {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: var(--sp-2) var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line);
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
