<script lang="ts">
  // Your devices, a line each: on, off or asleep, disk trouble, updates
  // waiting (they do not buzz the phone). Tap one for the rest, and see what
  // was wrong on a chosen day. Read only, from /api/v1/kora. "None reported"
  // means Kora holds nothing, not that all is well.
  import { onMount } from 'svelte';
  import Icon from './Icon.svelte';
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
    ok: 'On',
    trouble: 'On',
    silent: 'Off, not answering',
    asleep: 'Asleep',
    never_heard: 'Not heard from yet',
    off_on_purpose: 'Off on purpose',
    not_enrolled: 'Not watched',
    watched: 'On, watched by another device',
    watched_trouble: 'On, watched by another device',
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
  const heard = (d: Device) => (d.heartbeat_age_s === null ? 'never' : `${ageWords(d.heartbeat_age_s * 1000)} ago`);
  const FAULT = DISK.filter((k) => k !== 'disk_full' && k !== 'disk_filling_trend');
  // the one line of a device: only what is true and worth a word, and only
  // trouble has colour
  const diskTrouble = (open: Incident[]) => {
    if (of(open, FAULT).length) return 'disk fault';
    return of(open, ['disk_full']).length ? 'disk nearly full' : null;
  };
  const extras = (open: Incident[]) => {
    const out: string[] = [];
    if (of(open, ['disk_filling_trend']).length) out.push('disk filling up');
    if (of(open, ['reboot_needed']).length) out.push('restart needed');
    else if (of(open, UPDATES).length) out.push('updates waiting');
    return out;
  };
  const QUIET = ['asleep', 'off_on_purpose'];
  // trouble first, then what is on, then asleep or off on purpose
  const lines = $derived(
    (data?.devices ?? [])
      .map((d) => {
        const open = openOn(d);
        const disk = diskTrouble(open);
        const trouble = d.state === 'silent' || !!disk;
        const rank = trouble ? 0 : QUIET.includes(d.state) ? 2 : 1;
        return { d, open, disk, rank, more: extras(open) };
      })
      .sort((a, b) => a.rank - b.rank),
  );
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

<section aria-labelledby="devices-title">
  <h2 id="devices-title">Your devices</h2>
  {#if failed}
    <div role="alert" data-testid="devices-stale">
      <p>{data ? 'Cannot read the latest. These devices are out of date.' : 'Cannot read your devices. Nothing is shown.'}</p>
      <button class="btn" type="button" onclick={() => void load()}>Try again</button>
    </div>
  {/if}

  {#if !data}
    {#if !failed}<p class="hint" role="status">Loading</p>{/if}
  {:else if data.devices.length === 0}
    <p class="hint">Kora knows no device.</p>
  {:else}
    <ul data-testid="devices">
      {#each lines as { d, open, disk, rank, more } (d.device)}
        <li class="box" class:trouble={rank === 0} class:dim={rank === 2} data-testid="device">
          <details>
            <summary>
              <span class="line">
                <strong>{d.name || d.device}</strong>
                <span class="hint">
                  <span class:bad={d.state === 'silent'}>{STATES[d.state] ?? d.state}</span>{#if disk}&nbsp;· <span class="bad">{disk}</span>{/if}{more.map((m) => ` · ${m}`).join('')}
                </span>
                <span class="chevron" aria-hidden="true"><Icon name="chevron" /></span>
              </span>
            </summary>
            <dl>
              <dt>Last heard</dt>
              <dd>{heard(d)}</dd>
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
                  <a href={`/kora?view=logs&id=${i.id}`}>{i.what ?? i.title}</a>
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
          </details>
        </li>
      {/each}
    </ul>
    <p class="hint note">Only devices Kora knows are listed.</p>

    <details class="past">
      <summary class="more">What was wrong on a day</summary>
      <label class="day">
        Day
        <input type="date" bind:value={day} />
      </label>
      {#if range}
        <div data-testid="day">
          {#if partial}<p role="alert">Only the newest 500 problems are searched, so this day may be incomplete.</p>{/if}
          {#if onDay.length === 0}
            <p>Kora holds no problem for that day.</p>
          {:else}
            <ul>
              {#each onDay as i (i.id)}
                <li>
                  <a class="box link" href={`/kora?view=logs&id=${i.id}`}>
                    <strong>{i.devices.map(nameOf).join(', ')}</strong>
                    <span class="hint">{said(i)}</span>
                    <span class="hint">Since {when(i.opened_ms)}</span>
                  </a>
                </li>
              {/each}
            </ul>
          {/if}
        </div>
      {/if}
    </details>
  {/if}
</section>

<style>
  h2 {
    font-size: var(--fs-l);
    margin: 0 0 var(--sp-2);
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .box {
    padding: var(--sp-2) var(--sp-3);
    border-radius: var(--radius);
    background: var(--ink-2);
    border: 1px solid var(--line);
    color: inherit;
    overflow-wrap: anywhere;
  }

  .link {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
  }

  summary {
    display: flex;
    align-items: center;
    min-height: 44px;
    cursor: pointer;
    list-style: none;
  }

  summary::-webkit-details-marker {
    display: none;
  }

  .line {
    display: flex;
    flex: 1;
    align-items: center;
    gap: var(--sp-2);
  }

  .line > .hint {
    flex: 1;
    text-align: right;
  }

  .chevron {
    display: inline-flex;
    flex: none;
    color: var(--text-dim);
  }

  details[open] > summary .chevron {
    transform: rotate(90deg);
  }

  .trouble {
    border-color: var(--needs);
    border-left-width: 4px;
  }

  .dim {
    opacity: 0.65;
  }

  .note {
    margin: var(--sp-2) 0 0;
  }

  .past {
    margin-top: var(--sp-4);
  }

  .more {
    color: var(--live);
  }

  .bad {
    color: var(--needs);
    font-weight: 700;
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
    margin: var(--sp-2) 0 0;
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
