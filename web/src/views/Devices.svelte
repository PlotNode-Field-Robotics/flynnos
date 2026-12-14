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
  import { getDevices, type Device, type DeviceJob, type DevicesResponse, type ReadyDevice } from '../lib/devices';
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
  const unlooked = $derived(!!data?.reach && data.devices.some((d) => d.state === 'ready' && d.up === null && d.checked_ms === null));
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

  const label = (d: Device) => (d.state === 'waiting' ? d.says_about_itself.name || d.id : d.name);
  const result = (j: DeviceJob) =>
    j.ok === true ? 'worked' : j.ok === false ? (j.summary ?? 'did not work') : j.state === 'running' ? 'still running' : (j.summary ?? j.state);
</script>

{#snippet chip(d: Device)}
  {#if d.state === 'waiting'}
    <span class="chip waiting" data-how="waiting">Waiting for your yes</span>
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

    {#if data.devices.length === 0}
      <p class="quiet" data-testid="empty">
        No devices yet. To add one, ask Claude in a chat for the setup line, run it once on the device, and tell Claude yes.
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
                <p>
                  Nothing can run on it until you tell Claude yes to it in a chat. Everything below is what the device wrote about itself; nobody has checked it.
                </p>
              </div>
              <dl class="facts">
                <dt>Name</dt><dd>{s.name || 'none given'}</dd>
                <dt>For</dt><dd>{s.job || 'none given'}</dd>
                <dt>System</dt><dd>{s.system || 'none given'}</dd>
                <dt>Addresses</dt><dd>{s.addresses.join(', ') || 'none given'}</dd>
                <dt>Login</dt><dd>{s.login || 'none given'}{s.port ? `, port ${s.port}` : ''}</dd>
                {#if s.tags.length}<dt>Tags</dt><dd>{s.tags.join(', ')}</dd>{/if}
              </dl>
              {#if s.notes}<p class="plain">{s.notes}</p>{/if}
            {:else}
              <dl class="facts">
                <dt>For</dt><dd>{open.job || 'not written down'}</dd>
                <dt>System</dt><dd>{open.system || 'not written down'}</dd>
                <dt>Seen</dt>
                <dd>
                  {#if open.up !== null && open.checked_ms !== null}{open.up ? 'Answered' : 'Did not answer'} {age(open.checked_ms)}{:else if open.checked_ms !== null}Last seen {age(open.checked_ms)}, too long ago to say if it is up{:else}Not looked at yet{/if}
                </dd>
                <dt>Last used</dt>
                <dd data-testid="last-used">{open.last_used_ms !== null ? age(open.last_used_ms) : 'Nothing has been run on it'}</dd>
              </dl>

              <h3>Ways in</h3>
              {#if open.addresses.length === 0}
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
