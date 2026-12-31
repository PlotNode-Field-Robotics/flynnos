<script lang="ts">
  // Home answers "is everything OK, what changed, what needs me" at a glance
  // (F-057.1, F-063.4). Every number and word here comes from the server's
  // answers (/api/v1/home/*): a value nobody collected is left out, and a
  // part with nothing to show says why it is empty (RL-16). The greeting is
  // worked out from this device's clock when the page runs.
  import Focus from '../lib/Focus.svelte';
  import Linked from '../lib/Linked.svelte';
  import { onMount } from 'svelte';
  import AssetsWaiting from '../lib/AssetsWaiting.svelte';
  import { registerActions } from '../lib/actions.svelte';
  import { sayError } from '../lib/auth';
  import { devicesSummary, getDevices, type DevicesResponse } from '../lib/devices';
  import { ago, greeting } from '../lib/greeting';
  import Line from '../lib/Line.svelte';
  import RulesWaiting from '../lib/RulesWaiting.svelte';
  import StillLive from '../lib/StillLive.svelte';
  import { replacedBy, type Proposal } from '../lib/proposal';
  import { getDigest, getHealth, markCaughtUp, type LookBack } from '../lib/home';
  import { hrefFor, itemHref, keepInStep, keptInStep, linkClick, openItem } from '../lib/router.svelte';
  import { buildId, status } from '../lib/status.svelte';
  import Tiles from '../lib/Tiles.svelte';
  import Toolbar from '../lib/Toolbar.svelte';
  import type { DigestResponse, HealthStrip, Outcome } from '../lib/types';

  let now = $state(new Date());
  let digest = $state<DigestResponse | null>(null);
  let digestFailed = $state(false);
  /** Rules confirmed here, to say what each one leaves live (FT-483). */
  let confirmed = $state<Proposal[]>([]);
  let health = $state<HealthStrip | null>(null);
  let healthFailed = $state(false);
  let devices = $state<DevicesResponse | null>(null);
  let devicesFailed = $state(false);
  // the look-back picked on this history step, so Back returns to it (FT-1677)
  const kept = keptInStep('look');
  let back = $state<LookBack>(kept === 24 || kept === 168 ? { hours: kept } : null);
  let busy = $state(false);
  let note = $state('');
  let problem = $state('');

  const when = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

  // the newest answer wins: an older, slower one never overwrites it
  let digestSeq = 0;
  let healthSeq = 0;
  let devicesSeq = 0;

  async function loadDigest() {
    const mine = ++digestSeq;
    try {
      const d = await getDigest(back);
      if (mine !== digestSeq) return;
      digest = d;
      digestFailed = false;
    } catch {
      // a 401 already sent the person to sign-in (api.ts); anything else is shown
      if (mine === digestSeq) digestFailed = true;
    }
  }

  async function loadHealth() {
    const mine = ++healthSeq;
    try {
      const h = await getHealth();
      if (mine !== healthSeq) return;
      health = h;
      healthFailed = false;
    } catch {
      if (mine === healthSeq) healthFailed = true;
    }
  }

  // the Devices screen's own call, never the watch list (FT-1670)
  async function loadDevices() {
    const mine = ++devicesSeq;
    try {
      const d = await getDevices();
      if (mine !== devicesSeq) return;
      devices = d;
      devicesFailed = false;
    } catch {
      if (mine === devicesSeq) devicesFailed = true;
    }
  }

  const reload = () => {
    void loadDigest();
    void loadHealth();
    void loadDevices();
  };

  async function catchUp() {
    const d = digest;
    if (!d || busy) return;
    busy = true;
    problem = '';
    note = '';
    try {
      await markCaughtUp(d.head);
      back = null;
      keepInStep('look', null);
      note = 'Marked caught up. New changes will show here.';
      await loadDigest();
    } catch (e) {
      problem = sayError(e);
    } finally {
      busy = false;
    }
  }

  function look(b: LookBack) {
    back = b;
    keepInStep('look', b?.hours ?? null);
    note = '';
    problem = '';
    void loadDigest();
  }

  onMount(() => {
    reload();
    const stop = registerActions([
      {
        id: 'home.caught-up',
        label: 'Mark caught up',
        touch: 'button',
        enabled: () => digest !== null,
        run: catchUp,
      },
      {
        id: 'home.look-back-day',
        label: 'Look back a day',
        touch: 'button',
        enabled: () => digest !== null && back?.hours !== 24,
        run: () => look({ hours: 24 }),
      },
      {
        id: 'home.look-back-week',
        label: 'Look back a week',
        touch: 'button',
        enabled: () => digest !== null && back?.hours !== 168,
        run: () => look({ hours: 168 }),
      },
      {
        id: 'home.since-mark',
        label: 'Back to since last caught up',
        touch: 'button',
        enabled: () => digest !== null && back !== null,
        run: () => look(null),
      },
    ]);
    // the clock behind the greeting and the "ago" words, and a slow look at
    // the server in case a notice was missed
    const tick = setInterval(() => {
      now = new Date();
      if (document.visibilityState === 'visible') reload();
    }, 30_000);
    const onVisible = () => {
      if (document.visibilityState !== 'visible') return;
      now = new Date();
      reload();
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      stop();
      clearInterval(tick);
      document.removeEventListener('visibilitychange', onVisible);
    };
  });

  // a change notice on the stream: look again shortly (one look for a burst)
  $effect(() => {
    const seq = status.lastSeq;
    if (seq === null) return;
    const t = setTimeout(reload, 800);
    return () => clearTimeout(t);
  });

  const hello = $derived(greeting(now));

  const OUTCOME: Record<Outcome, string> = {
    shipped: 'Shipped',
    reported: 'Status updates',
    decided: 'Decided',
    proposed: 'Proposed',
    opened: 'Opened',
    stuck: 'Stuck',
    updated: 'Updated',
  };

  const windowText = $derived.by(() => {
    if (!digest) return '';
    if (digest.mode === 'hours') return back?.hours === 168 ? 'In the last week' : 'In the last day';
    if (digest.mode === 'mark' && digest.since_ms) return `Since you marked caught up, ${when.format(new Date(digest.since_ms))}`;
    return '';
  });

  const door = $derived(
    status.reach === 'up'
      ? { tone: 'up', text: 'Answering' }
      : status.reach === 'down'
        ? { tone: 'down', text: 'Not reachable' }
        : { tone: 'none', text: 'Checking' },
  );

  const ARCADE_WORD = { up: 'Up', needs: 'Needs a look', stale: 'Stale', unknown: 'No readings yet' } as const;
  const ARCADE_TONE = { up: 'up', needs: 'needs', stale: 'needs', unknown: 'none' } as const;

  const num = (v: number | null, unit: string) => (v === null ? null : `${Math.round(v)}${unit}`);

  const arcadeFacts = $derived.by(() => {
    const a = health?.arcade;
    if (!a) return [];
    const out: string[] = [];
    const add = (label: string, v: string | null) => v && out.push(`${label} ${v}`);
    add('CPU', num(a.cpu_pct, '%'));
    add('Memory', num(a.memory_pct, '%'));
    add('Disk', num(a.disk_pct, '%'));
    add('Temperature', num(a.temp_c, '°C'));
    if (a.updates_pending !== null) out.push(`${a.updates_pending} update${a.updates_pending === 1 ? '' : 's'} waiting`);
    if (a.backup_ms !== null && health) out.push(`Backup ${ago((health.at_ms - a.backup_ms) / 1000)}`);
    if (a.age_s !== null) out.push(`Read ${ago(a.age_s)}`);
    return out;
  });

  const devicesText = $derived.by(() => {
    if (!devices) return devicesFailed ? 'Devices: cannot load them right now.' : 'Devices: loading';
    const out = [devices.devices.length ? `Devices: ${devicesSummary(devices.devices)}.` : 'Devices: none yet.'];
    if (!devices.reach) out.push('Up or off is not known: this service has no way to reach devices.');
    if (devicesFailed) out.push('Stale: cannot refresh. This is the last answer.');
    return out.join(' ');
  });
  const devicesNeed = $derived(devicesFailed || !!devices?.devices.some((d) => d.state === 'waiting'));
</script>

{#snippet lines(list: DigestResponse['finished'])}
  <ul class="lines">
    {#each list as l (l.outcome)}
      <li data-outcome={l.outcome}>
        <span class="outcome">{OUTCOME[l.outcome]} {l.count}</span>
        <span class="items">
          {#each l.items as it, i (it.id)}{i > 0 ? ', ' : ''}<a class="mono" href={itemHref(it.id)} onclick={(e) => openItem(e, it.id)}>{it.id}</a>{it.title ? ` ${it.title}` : ''}{/each}{l.count > l.items.length ? `, and ${l.count - l.items.length} more` : ''}
        </span>
      </li>
    {/each}
  </ul>
{/snippet}

  <div class="page">
    <h1>Home</h1>
    <p class="greeting" data-testid="greeting">{hello}</p>

    <!-- The Line (FT-264): one sentence from templates and real values -->
    <Line />

    <!-- The widgets (FT-54): only the ones turned on, real values only -->
    <Tiles {health} {healthFailed} />

    <!-- what matters now (FT-2022); nothing until the server sends the groups -->
    {#if digest}<Focus {digest} />{/if}

    {#if digest?.proposals}
      <RulesWaiting proposals={digest.proposals} ondone={loadDigest} onconfirmed={(list: Proposal[]) => (confirmed = [...confirmed, ...list])} />
    {/if}
    {#each confirmed.flatMap((p) => replacedBy(p)) as r (r.of)}
      <StillLive of={r.of} replaces={r.replaces} />
    {/each}
    <AssetsWaiting />

    <section aria-labelledby="h-digest" class="block">
      <h2 id="h-digest">Since you last looked</h2>
      {#if !digest}
        {#if digestFailed}
          <p class="problem" role="alert">Cannot load what changed. Check the connection; this page tries again by itself.</p>
        {:else}
          <p class="hint" role="status">Loading</p>
        {/if}
      {:else}
        {#if digestFailed}
          <p class="problem" role="alert">Cannot refresh what changed. Showing the last answer.</p>
        {/if}
        {#if digest.mode === 'none'}
          <p class="hint">
            No catch-up point is set, so nothing is compared. Mark caught up to start from now, or look back a day or a week.
          </p>
        {:else}
          <p class="hint" data-testid="window">{windowText}</p>
          {#if digest.changed_total === 0}
            <p class="quiet">
              {digest.mode === 'mark' ? 'Nothing has changed.' : 'Nothing changed in that time.'}
            </p>
          {/if}
        {/if}
        {#if digest.finished.length > 0}
          <div class="group" data-group="finished">
            <h3>Finished</h3>
            {@render lines(digest.finished)}
          </div>
        {/if}
        {#each digest.groups as g (g.name)}
          <div class="group">
            <h3>{g.name}</h3>
            {@render lines(g.lines)}
          </div>
        {/each}
        {#if digest.rolled.readings > 0}
          <p class="hint" data-rolled="readings">{digest.rolled.readings} reading{digest.rolled.readings === 1 ? '' : 's'} recorded.</p>
        {/if}
        {#if digest.rolled.checkpoints > 0}
          <p class="hint" data-rolled="checkpoints">
            <a href={hrefFor('loops')} onclick={(e) => linkClick(e, 'loops')}>{digest.rolled.checkpoints} checkpoint{digest.rolled.checkpoints === 1 ? '' : 's'} written.</a>
          </p>
        {/if}
        {#if digest.hidden_groups > 0}
          <p class="hint">And {digest.hidden_groups} more workstream{digest.hidden_groups === 1 ? '' : 's'} with changes.</p>
        {/if}
        {#if note}<p class="msg" role="status">{note}</p>{/if}
        {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
        <Toolbar
          label="Catch up"
          ids={['home.caught-up', 'home.look-back-day', 'home.look-back-week', 'home.since-mark']}
          primary={['home.caught-up']}
          {busy}
        />
      {/if}
    </section>

    {#if digest}
      <section aria-labelledby="h-loops" class="block">
        <h2 id="h-loops">Open loops</h2>
        {#if digest.open_loops.total === 0}
          <p class="quiet">No open loops.</p>
        {:else}
          <ul class="rows">
            {#each digest.open_loops.rows as r (r.id)}
              <li><a class="mono" href={hrefFor('loops')} onclick={(e) => linkClick(e, 'loops')}>{r.id}</a> <Linked text={r.text ?? ''} /></li>
            {/each}
          </ul>
          {#if digest.open_loops.total > digest.open_loops.rows.length}
            <p class="hint">
              <a href={hrefFor('loops')} onclick={(e) => linkClick(e, 'loops')}>And {digest.open_loops.total - digest.open_loops.rows.length} more</a>.
            </p>
          {/if}
        {/if}
        <p class="ways">
          <a href={hrefFor('loops')} onclick={(e) => linkClick(e, 'loops')}>Checkpoints and open loops</a>
          <a href={hrefFor('work')} onclick={(e) => linkClick(e, 'work')}>Work: who holds what</a>
        </p>
      </section>
    {/if}

    <section aria-labelledby="h-health" class="block">
      <h2 id="h-health">Health</h2>
      {#if healthFailed}
        <p class="problem" role="alert">Cannot read health right now.</p>
      {/if}
      <ul class="tiles">
        <li class="tile" data-tone={health ? ARCADE_TONE[health.arcade.state] : 'none'} data-tile="arcade">
          <span class="label">ARCADE</span>
          <span class="value">{health ? ARCADE_WORD[health.arcade.state] : 'Checking'}</span>
          {#each health?.arcade.why ?? [] as w (w)}
            <span class="fact warn">{w}</span>
          {/each}
          {#each arcadeFacts as f (f)}
            <span class="fact">{f}</span>
          {/each}
        </li>
        <li class="tile" data-tone={door.tone} data-tile="portal">
          <span class="label">Portal</span>
          <span class="value">{door.text}</span>
          {#if health}<span class="fact">{health.portal.server}</span>{/if}
          <span class="fact">This copy <span class="mono">{buildId}</span>{status.stale ? ', behind the server' : ''}</span>
          {#if health?.portal.web && health.portal.web !== buildId}
            <span class="fact">Server has <span class="mono">{health.portal.web}</span></span>
          {/if}
        </li>
      </ul>
      <p class="ways" data-testid="devices-line" data-needs={devicesNeed}>
        <a href={hrefFor('devices')} onclick={(e) => linkClick(e, 'devices')}>{devicesText}</a>
      </p>
    </section>
  </div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    max-width: 90ch;
  }

  .greeting {
    font-size: var(--fs-l);
    color: var(--text-dim);
  }

  .block {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  h3 {
    font-size: var(--fs-m);
    font-weight: 600;
    margin-top: var(--sp-2);
  }

  .hint,
  .quiet {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .ways {
    display: flex;
    flex-wrap: wrap;
    column-gap: var(--sp-4);
    font-size: var(--fs-s);
  }

  .ways a {
    display: inline-flex;
    align-items: center;
    min-height: 44px;
  }

  .ways[data-needs='true'] a {
    color: var(--needs);
  }

  .msg {
    color: var(--up);
    font-size: var(--fs-s);
  }

  .problem {
    color: var(--needs);
    font-size: var(--fs-s);
  }

  .group {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    padding: var(--sp-3) var(--sp-4);
    border-radius: var(--radius);
    background: var(--ink-2);
    border: 1px solid var(--line);
  }

  .lines,
  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
  }

  .lines li {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
    align-items: baseline;
  }

  .outcome {
    font-weight: 600;
    min-width: 7.5em;
  }

  .lines li[data-outcome='shipped'] .outcome,
  .lines li[data-outcome='reported'] .outcome {
    color: var(--up);
  }

  .lines li[data-outcome='stuck'] .outcome {
    color: var(--needs);
  }

  .items {
    color: var(--text-dim);
    overflow-wrap: anywhere;
  }

  .tiles {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(190px, 1fr));
    gap: var(--sp-3);
  }

  .tile {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    padding: var(--sp-4);
    border-radius: var(--radius);
    background: var(--ink-2);
    border: 1px solid var(--line);
    border-left-width: 3px;
  }

  .tile[data-tone='up'] {
    border-left-color: var(--up);
  }

  .tile[data-tone='down'] {
    border-left-color: var(--down);
  }

  .tile[data-tone='needs'] {
    border-left-color: var(--needs);
  }

  .label {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .value {
    font-size: var(--fs-l);
    font-weight: 600;
  }

  .fact {
    color: var(--text-dim);
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }

  .fact.warn {
    color: var(--needs);
  }

  .tile[data-tone='up'] .value {
    color: var(--up);
  }

  .tile[data-tone='down'] .value {
    color: var(--down);
  }

  .tile[data-tone='needs'] .value {
    color: var(--needs);
  }

  .mono {
    font-family: var(--font-mono);
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }

  /* an id is one word: never "FT-" on one line and the number on the next */
  a.mono,
  .rows .mono {
    white-space: nowrap;
  }
</style>
