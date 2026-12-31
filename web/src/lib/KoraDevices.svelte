<script lang="ts">
  // Every device Kora knows on one page, and what was wrong on a chosen day.
  // Read only, from /api/v1/kora. "None reported" means Kora holds nothing,
  // not that all is well.
  import { onMount } from 'svelte';
  import { ageWords } from './loops';
  import { getDevices, type Device, type Incident } from './kora';

  const UPDATES = ['security_updates_waiting', 'mac_updates_waiting', 'held_packages', 'reboot_needed', 'ha_update_waiting'];
  const DISK = [
    'disk_full',
    'disk_filling_trend',
    'smart_worsening',
    'mac_smart_failing',
    'disk_io_errors',
    'ext4_errors',
    'fs_readonly',
    'usb_drive_dropped',
  ];
  const STATES: Record<string, string> = {
    ok: 'Up',
    trouble: 'Up, with a problem',
    silent: 'Not answering',
    asleep: 'Asleep or away',
    never_heard: 'Never heard from',
    off_on_purpose: 'Off on purpose',
    not_enrolled: 'No Tentacle',
    watched: 'Watched by another device',
    watched_trouble: 'Watched, with a problem',
    unknown_watcher_silent: 'Unknown: its watcher is silent',
  };

  let data = $state<Awaited<ReturnType<typeof getDevices>> | null>(null);
  let failed = $state(false);
  let day = $state('');

  async function load() {
    try {
      data = await getDevices();
      failed = false;
    } catch {
      failed = true;
    }
  }

  onMount(() => {
    void load();
    const tick = setInterval(() => {
      if (document.visibilityState === 'visible') void load();
    }, 60_000);
    return () => clearInterval(tick);
  });

  const when = (ms: number) =>
    new Date(ms).toLocaleString([], { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
  // a title says what happened; the units say to what, unless it names them already
  const said = (i: Incident) => {
    const units = (i.units ?? []).filter((u) => !i.title.includes(u));
    const what = i.what ?? i.title;
    return units.length ? `${what} (${units.join(', ')})` : what;
  };
  const nameOf = (id: string) => data?.devices.find((d) => d.device === id)?.name || id;
  const openOn = (d: Device) => (data?.incidents ?? []).filter((i) => i.open && i.devices.includes(d.device));
  const of = (list: Incident[], kinds: string[]) => list.filter((i) => i.playbooks?.some((p) => kinds.includes(p)));
  const rest = (list: Incident[]) => list.filter((i) => !i.playbooks?.some((p) => [...UPDATES, ...DISK].includes(p)));
  const heard = (d: Device) => (d.heartbeat_age_s === null ? '' : `, heard ${ageWords(d.heartbeat_age_s * 1000)} ago`);
  const running = (d: Device) =>
    !d.expected
      ? 'no list for this device'
      : `${d.expected.running} of ${d.expected.expected} running` +
        (d.expected.missing ? `, ${d.expected.missing} missing` : '') +
        (d.expected.unknown ? `, ${d.expected.unknown} unknown` : '');
  const unexplained = (d: Device) => {
    const u = data?.unexplained.find((x) => x.device === d.device);
    return u ? `${u.lines} lines, ${u.new_or_rising} kinds new or rising` : 'none reported';
  };

  // the chosen day, in this browser's time
  const range = $derived.by(() => {
    if (!day) return null;
    const from = new Date(`${day}T00:00:00`).getTime();
    return { from, to: from + 24 * 3_600_000 };
  });
  const onDay = $derived(
    range && data
      ? data.incidents.filter((i) => i.opened_ms < range.to && (i.open || (i.closed_ms ?? 0) >= range.from))
      : [],
  );
  const partial = $derived(!!range && !!data?.recentFull && data.oldestRecent >= range.from);
</script>

{#if failed}
  <div role="alert" data-testid="stale">
    <p>{data ? 'Cannot read the latest. What is below is out of date.' : 'Cannot read Kora. Nothing is shown.'}</p>
    <button class="btn" type="button" onclick={() => void load()}>Try again</button>
  </div>
{/if}

{#if !data}
  {#if !failed}<p class="hint" role="status">Loading</p>{/if}
{:else}
  <label class="day">
    What was wrong on a day
    <input type="date" bind:value={day} />
  </label>

  {#if range}
    <section data-testid="day">
      {#if partial}<p role="alert">Only the newest 500 problems are searched, so this day may be incomplete.</p>{/if}
      {#if onDay.length === 0}
        <p>Kora holds no problem for that day.</p>
      {:else}
        <ul>
          {#each onDay as i (i.id)}
            <li>
              <a class="card" href={`/kora?id=${i.id}`}>
                <strong>{i.devices.map(nameOf).join(', ')}</strong>
                <span class="hint">{said(i)}</span>
                <span class="hint">Since {when(i.opened_ms)}</span>
              </a>
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  {:else}
    <ul data-testid="devices">
      {#each data.devices as d (d.device)}
        {@const open = openOn(d)}
        <li class="card" data-testid="device">
          <strong>{d.name || d.device}</strong>
          <span>{STATES[d.state] ?? d.state}{heard(d)}</span>
          <dl>
            <dt>Tentacle</dt>
            <dd>{d.tentacle_version || 'none'}</dd>
            <dt>Updates waiting</dt>
            <dd>
              {of(open, UPDATES)
                .map((i) => i.title)
                .join('; ') || 'none reported'}
            </dd>
            <dt>Disk</dt>
            <dd>
              {of(open, DISK)
                .map((i) => i.title)
                .join('; ') || 'no problem reported'}
            </dd>
            <dt>Services</dt>
            <dd>{running(d)}</dd>
            <dt>Other open problems</dt>
            <dd>
              {#each rest(open) as i (i.id)}
                <a href={`/kora?id=${i.id}`}>{i.what ?? i.title}</a>
              {:else}
                none
              {/each}
            </dd>
            <dt>Unexplained errors</dt>
            <dd>{unexplained(d)}</dd>
            {#if d.collectors_failing?.length}
              <dt>Not collecting</dt>
              <dd>{d.collectors_failing.join(', ')}</dd>
            {/if}
          </dl>
        </li>
      {/each}
    </ul>
    <p class="hint">Only devices Kora knows are listed.</p>
  {/if}
{/if}

<style>
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .card {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    padding: var(--sp-3) var(--sp-4);
    border-radius: var(--radius);
    background: var(--ink-2);
    border: 1px solid var(--line);
    color: inherit;
    overflow-wrap: anywhere;
  }

  .day {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
    align-items: center;
  }

  .day input {
    min-height: 44px;
  }

  dl {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: var(--sp-1) var(--sp-3);
    margin: 0;
  }

  dt,
  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  dd {
    margin: 0;
  }

  dd a {
    display: block;
  }
</style>
