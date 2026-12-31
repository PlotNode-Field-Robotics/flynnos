<script lang="ts">
  // What Kora noted in the logs: her open problems, guessed ones too, and one
  // of them in full. The title is text from a device's log and is only ever
  // text. Read only, apart from stopping phone notices.
  import { onMount } from 'svelte';
  import { ageWords } from './loops';
  import { getKora, snooze, type Incident, type Kora } from './kora';

  let { picked }: { picked: string | null } = $props();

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

  const one = $derived(data?.incidents.find((i) => i.id === picked));
  // the ones Kora has advice for first
  const open = $derived(
    (data?.incidents ?? []).filter((i) => i.open).sort((a, b) => Number(!!b.what) - Number(!!a.what)),
  );
  const where = (i: Incident) => i.devices.map((d) => data?.names[d] ?? d).join(', ');
  const since = (i: Incident) => `${ageWords(now - i.opened_ms)} ago`;
  const stopped = (i: Incident) => (i.snoozed_until ?? 0) > now;
  const when = (ms: number) =>
    new Date(ms).toLocaleString([], { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
</script>

<p><a class="back" href="/kora">Back to Kora</a></p>

{#if failed}
  <div class="card stale" role="alert" data-testid="stale">
    <p>{data ? 'Cannot read the latest. What is below is out of date.' : 'Cannot read Kora. Nothing is shown.'}</p>
    <button class="btn" type="button" onclick={() => void load()}>Try again</button>
  </div>
{/if}

{#if !data}
  {#if !failed}<p class="hint" role="status">Loading</p>{/if}
{:else if picked}
  <p><a class="back" href="/kora?view=logs">All she noted</a></p>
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
{:else if open.length === 0}
  <p data-testid="none">Kora has no open problem.</p>
{:else}
  <h2 id="open-title">What Kora noted in the logs</h2>
  <ul data-testid="problems" aria-labelledby="open-title">
    {#each open as i (i.id)}
      <li class="card">
        <a class="problem" href={`/kora?view=logs&id=${i.id}`}>
          <strong>{i.what ?? i.title}</strong>
          <span class="hint">{where(i)}, {since(i)}{stopped(i) ? ', snoozed' : ''}</span>
        </a>
      </li>
    {/each}
  </ul>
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

  .back {
    display: inline-block;
    min-height: 44px;
  }

  .problem {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    min-height: 44px;
    color: inherit;
  }

  .card {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-3) var(--sp-4);
    border-radius: var(--radius);
    background: var(--ink-2);
    border: 1px solid var(--line);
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
</style>
