<script lang="ts">
  // Kora: what is wrong, on which device, what to do, since when. A phone
  // notice links here as /kora?id=<incident>. Opening the link changes
  // nothing: snoozing takes a tap. Every word about a problem comes from
  // GET /api/v1/kora/incidents; the title is text from a device's log and is
  // only ever text.
  import { onMount } from 'svelte';
  import { ageWords } from '../lib/loops';
  import KoraDevices from '../lib/KoraDevices.svelte';
  import KoraMarks from '../lib/KoraMarks.svelte';
  import { alertLabels, getKora, snooze, type Incident, type Kora } from '../lib/kora';
  import { hrefFor, linkClick, route } from '../lib/router.svelte';

  let data = $state<Kora | null>(null);
  let failed = $state(false);
  let refused = $state(false);
  let now = $state(Date.now());

  // the newest answer wins
  let seq = 0;

  async function load() {
    const mine = ++seq;
    try {
      const r = await getKora();
      if (mine !== seq) return;
      data = r;
      failed = false;
    } catch {
      // a 401 already sent the person to sign-in (api.ts)
      if (mine === seq) failed = true;
    }
  }

  onMount(() => {
    void load();
    const tick = setInterval(() => {
      now = Date.now();
      if (document.visibilityState === 'visible') void load();
    }, 60_000);
    return () => clearInterval(tick);
  });

  async function quiet(id: string, hours: number | null) {
    refused = false;
    try {
      await snooze(id, hours);
      await load();
    } catch {
      refused = true;
    }
  }

  const picked = $derived(new URLSearchParams(route.search).get('id'));
  const devices = $derived(!picked && new URLSearchParams(route.search).get('view') === 'devices');
  const one = $derived(data?.incidents.find((i) => i.id === picked));
  // the ones Kora has advice for first
  const open = $derived(
    (data?.incidents ?? []).filter((i) => i.open).sort((a, b) => Number(!!b.what) - Number(!!a.what)),
  );
  const where = (i: Incident) => i.devices.map((d) => data?.names[d] ?? d).join(', ');
  const alertsOf = (id: string) => (data?.alerts ?? []).filter((a) => a.incident === id);
  const marked = $derived((data?.forYou ?? []).filter((a) => a.score?.who === 'flynn').length);
  // the alerts drawn inside a problem's card: those not already in "For you to check"
  const rowsOf = (i: Incident) => {
    const shown = new Set((data?.forYou ?? []).map((a) => a.id));
    return alertLabels(
      alertsOf(i.id).filter((a) => !shown.has(a.id)),
      i.devices.length > 1 ? (data?.names ?? {}) : null,
      when,
    );
  };
  // a card with no buttons says why
  const noMarks = (i: Incident) => {
    const own = alertsOf(i.id);
    // the server sends no more than 500, so an older one may still be kept
    if (own.length === 0 && (data?.alerts.length ?? 0) >= 500) return 'Nothing to mark here: this page shows only the newest 500 alerts.';
    if (own.length === 0) return 'Nothing to mark: Kora keeps no alert for this one.';
    return 'Mark it under "For you to check", above.';
  };
  const since = (i: Incident) => `${ageWords(now - i.opened_ms)} ago`;
  const stopped = (i: Incident) => (i.snoozed_until ?? 0) > now;
  const when = (ms: number) =>
    new Date(ms).toLocaleString([], { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
</script>

<div class="page">
  <h1>Kora</h1>
  <p class="views">
    {#if devices}<a href="/kora">Problems</a>{:else}<a href="/kora?view=devices">All devices</a>{/if}
  </p>

  {#if devices}
    <KoraDevices />
  {:else}
    <p class="hint" data-testid="problems-only">This page shows problems only, not how every device is doing.</p>

  {#if data?.undelivered.length}
    <div class="stale" role="alert" data-testid="undelivered">
      <p>These phone notices could not be sent yet:</p>
      <ul>
        {#each data.undelivered as u (u.incident + u.title)}
          <li>{u.title}, since {when(u.since_ms)}</li>
        {/each}
      </ul>
    </div>
  {/if}

  {#if failed}
    <div class="stale" role="alert" data-testid="stale">
      <p>{data ? 'Cannot read the latest. What is below is out of date.' : 'Cannot read Kora. Nothing is shown.'}</p>
      <button class="btn" type="button" onclick={() => void load()}>Try again</button>
    </div>
  {/if}

  {#if !data}
    {#if !failed}<p class="hint" role="status">Loading</p>{/if}
  {:else if picked}
    <p><a href={hrefFor('kora')} onclick={(e) => linkClick(e, 'kora')}>All problems</a></p>
    {#if !one}
      <p data-testid="gone">Kora no longer keeps this one.</p>
    {:else}
      <section class="card" data-testid="incident">
        <h2>{one.what ?? 'A problem'}: {where(one)}</h2>
        {#if !one.open}<p data-testid="closed">Kora no longer sees it.</p>{/if}
        <dl>
          <dt>What to do</dt>
          <dd>{one.todo ?? 'Kora has no fixed advice for this one.'}</dd>
          <dt>Since</dt>
          <dd>{since(one)}</dd>
          <dt>From the device</dt>
          <dd class="raw">{one.title}</dd>
        </dl>
        {#if refused}<p role="alert">That did not work. Try again.</p>{/if}
        {#if !data.phone}
          <p class="hint" data-testid="phone-off">Phone notices are off.</p>
        {:else if stopped(one)}
          <p data-testid="snoozed">Phone notices about this are off until {when(one.snoozed_until ?? 0)}.</p>
          <button class="btn" type="button" onclick={() => void quiet(one.id, 0)}>Tell me again</button>
        {:else if one.open}
          <div class="row">
            <button class="btn" type="button" onclick={() => void quiet(one.id, null)}>Got it</button>
            <button class="btn" type="button" onclick={() => void quiet(one.id, 24)}>Snooze 1 day</button>
            <button class="btn" type="button" onclick={() => void quiet(one.id, 168)}>Snooze 1 week</button>
          </div>
          <p class="hint">
            "Got it" stops phone notices while the problem lasts, 30 days at most. If it gets worse you are told again.
            Nothing on the device changes.
          </p>
          {#if one.shared_notice}
            <p class="hint">This is part of one notice for several devices. Stopping it stops that notice.</p>
          {/if}
        {/if}
      </section>
    {/if}
    {#each alertsOf(picked) as a (a.id)}
      <div class="card" data-testid="alert">
        <span>{a.issue}</span>
        <KoraMarks row={a} reload={load} />
      </div>
    {/each}
  {:else}
    {#if data.forYou.length || data.forYouGone}
      <section data-testid="for-you" aria-labelledby="for-you-title">
        <h2 id="for-you-title">For you to check</h2>
        <p class="hint">
          Was each alert right? You have marked {marked} of {data.forYou.length}.
          {#if data.forYouGone}{data.forYouGone} of the chosen ones are no longer kept.{/if}
        </p>
        <ul>
          {#each data.forYou as a (a.id)}
            <li class="card">
              <strong>{a.issue}</strong>
              <span class="hint">{data.names[a.device] ?? a.device}, {when(a.time_ms)}</span>
              <KoraMarks row={a} reload={load} />
            </li>
          {/each}
        </ul>
      </section>
    {/if}
  {#if open.length === 0}
    <p data-testid="none">Kora has no open problem.</p>
  {:else}
    <h2 id="open-title">Open problems</h2>
    <ul data-testid="problems" aria-labelledby="open-title">
      {#each open as i (i.id)}
        <li class="card">
          <a class="problem" href={`/kora?id=${i.id}`}>
            <strong>{i.what ?? i.title}</strong>
            <span class="hint">{where(i)}, {since(i)}{stopped(i) ? ', snoozed' : ''}</span>
          </a>
          {#each rowsOf(i) as r (r.key)}
            <div class="alert-row" data-testid="problem-alert">
              <span>{r.label}</span>
              <KoraMarks row={r.row} reload={load} />
            </div>
          {:else}
            <span class="hint" data-testid="no-marks">{noMarks(i)}</span>
          {/each}
        </li>
      {/each}
    </ul>
  {/if}
  {/if}
  {/if}
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    max-width: 90ch;
  }

  .views a {
    display: inline-block;
    min-height: 44px;
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .problem {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    min-height: 44px;
    color: inherit;
  }

  .alert-row {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding-top: var(--sp-2);
    border-top: 1px solid var(--line);
  }

  .card,
  .stale {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    min-height: 44px;
    padding: var(--sp-3) var(--sp-4);
    border-radius: var(--radius);
    background: var(--ink-2);
    border: 1px solid var(--line);
    color: inherit;
    overflow-wrap: anywhere;
  }

  .stale {
    border-color: var(--needs);
    color: var(--needs);
  }

  dt,
  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  dd {
    margin: 0 0 var(--sp-2);
  }

  .raw {
    font-family: var(--font-mono);
    font-size: var(--fs-s);
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .row .btn {
    min-height: 44px;
  }
</style>
