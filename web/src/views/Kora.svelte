<script lang="ts">
  // Kora, to be read in one glance: one status line, what is wrong now, the
  // alerts that went to the phone, and the devices. What is wrong comes from
  // GET /api/v1/kora/page, picked by the server's own rule for what may go to
  // the phone; no line from a device's log is in a row. A phone notice links
  // here as /kora?id=<incident>. Opening the link changes nothing.
  import { onMount } from 'svelte';
  import Icon from '../lib/Icon.svelte';
  import { ageWords } from '../lib/loops';
  import KoraDevices from '../lib/KoraDevices.svelte';
  import KoraLog from '../lib/KoraLog.svelte';
  import { getPage, lasted, markAlert, snooze, statusOf, type KoraPage } from '../lib/kora';
  import { route } from '../lib/router.svelte';

  let data = $state<KoraPage | null>(null);
  let failed = $state(false);
  let refused = $state('');
  let busy = $state(false);
  let now = $state(Date.now());
  let readAt = $state(Date.now());

  // the newest answer wins
  let seq = 0;

  async function load() {
    const mine = ++seq;
    try {
      const r = await getPage();
      if (mine !== seq) return;
      data = r;
      failed = false;
      readAt = Date.now();
      now = readAt;
    } catch {
      // a 401 already sent the person to sign-in (api.ts)
      if (mine === seq) failed = true;
    }
  }

  onMount(() => {
    void load();
    const again = () => {
      now = Date.now();
      if (document.visibilityState === 'visible') void load();
    };
    const tick = setInterval(again, 60_000);
    document.addEventListener('visibilitychange', again);
    return () => {
      clearInterval(tick);
      document.removeEventListener('visibilitychange', again);
    };
  });

  async function send(id: string, what: () => Promise<unknown>) {
    if (busy) return;
    busy = true;
    refused = '';
    try {
      await what();
    } catch {
      refused = id;
    }
    await load();
    busy = false;
  }

  const query = $derived(new URLSearchParams(route.search));
  const picked = $derived(query.get('id'));
  const logs = $derived(query.get('view') === 'logs');
  // a notice about something neither wrong now nor alerted opens in the log list
  const known = $derived(
    !!picked && !!data && (data.wrong.some((w) => w.incident === picked) || data.alerts.some((a) => a.incident === picked)),
  );
  const elsewhere = $derived(logs || (!!picked && !!data && !known));
  // where a notice lands: its newest alert, or else its row
  const landing = $derived(
    data?.alerts.find((a) => a.incident === picked)?.id ?? data?.wrong.find((w) => w.incident === picked)?.key,
  );

  const status = $derived(statusOf(data, failed, now - readAt));
  const marked = $derived((data?.alerts ?? []).filter((a) => a.worth !== null));
  const worth = $derived(marked.filter((a) => a.worth).length);
  const unmarked = $derived((data?.alerts.length ?? 0) - marked.length);

  const when = (ms: number) =>
    new Date(ms).toLocaleString([], { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
  const day = (iso: string) => {
    const [y = 0, m = 1, d = 1] = iso.split('-').map(Number);
    return new Date(y, m - 1, d).toLocaleDateString('en-US', { month: 'long', day: 'numeric' });
  };

  function land(node: HTMLElement, here: boolean) {
    if (!here) return;
    node.focus({ preventScroll: true });
    node.scrollIntoView({ block: 'center' });
  }
</script>

<div class="page">
  <h1>Kora</h1>

  {#if elsewhere}
    <KoraLog {picked} />
  {:else}
    <div class="status" class:trouble={status.trouble} class:fine={status.fine} role="status" data-testid="status">
      <strong>{status.text}</strong>
      {#if data?.heard_ms}
        <span class="hint">Last heard from your devices {ageWords(now - data.heard_ms)} ago</span>
      {/if}
      {#if data && !data.phone}<span class="hint" data-testid="phone-off">Phone notices are off.</span>{/if}
    </div>
    {#if failed}
      <button class="btn retry" type="button" onclick={() => void load()}>Try again</button>
    {/if}

    {#if data}
      {#if data.undelivered.length}
        <div class="row-box trouble" role="alert" data-testid="undelivered">
          <p>These phone notices could not be sent yet:</p>
          <ul>
            {#each data.undelivered as u (u.incident + u.title)}
              <li>{u.title}, since {when(u.since_ms)}</li>
            {/each}
          </ul>
        </div>
      {/if}

      {#if data.wrong.length}
        <section aria-labelledby="wrong-title">
          <h2 id="wrong-title">Wrong now</h2>
          <ul data-testid="wrong">
            {#each data.wrong as w (w.key)}
              <li>
                <details class="row-box" class:trouble={w.snoozed_until === null} open={!!picked && w.incident === picked}>
                  <summary use:land={w.key === landing}>
                    <span class="title">
                      <strong>{w.who}: {w.what}</strong>
                      <span class="chevron" aria-hidden="true"><Icon name="chevron" /></span>
                    </span>
                    <span class="hint">for {ageWords(now - w.since_ms)}{w.snoozed_until === null ? '' : ', snoozed'}</span>
                    <span class="first">{w.first}</span>
                  </summary>
                  <p>{w.todo}</p>
                  <p class="hint">Since {when(w.since_ms)}</p>
                  {#if refused === w.key}<p role="alert">That did not work. Try again.</p>{/if}
                  {#if data.phone && w.incident}
                    <div class="buttons">
                      {#if w.snoozed_until !== null}
                        <p class="hint">Phone notices about this are off until {when(w.snoozed_until)}.</p>
                        <button class="btn" type="button" onclick={() => void send(w.key, () => snooze(w.incident, 0))}>Tell me again</button>
                      {:else}
                        <button class="btn" type="button" onclick={() => void send(w.key, () => snooze(w.incident, null))}>Got it</button>
                        <button class="btn" type="button" onclick={() => void send(w.key, () => snooze(w.incident, 24))}>Snooze 1 day</button>
                        <button class="btn" type="button" onclick={() => void send(w.key, () => snooze(w.incident, 168))}>Snooze 1 week</button>
                      {/if}
                    </div>
                  {/if}
                </details>
              </li>
            {/each}
          </ul>
        </section>
      {/if}

      <section aria-labelledby="alerts-title">
        <h2 id="alerts-title">Sent to your phone</h2>
        {#if data.alerts.length === 0}
          <p class="hint" data-testid="no-alerts">No alert has gone to your phone yet.</p>
        {:else}
          <p class="hint" data-testid="count">
            {marked.length ? `${worth} of ${marked.length} worth it` : 'None marked yet'}{unmarked && marked.length
              ? `, ${unmarked} not marked`
              : ''}, decision on {day(data.decide_on)}
          </p>
          <ul data-testid="alerts">
            {#each data.alerts as a (a.id)}
              {@const name = `${a.who}: ${a.what}, ${when(a.at_ms)}`}
              <li class="row-box alert" class:picked={a.id === landing} tabindex="-1" use:land={a.id === landing}>
                <div class="said">
                  <strong>{a.who}: {a.what}</strong>
                  <span class="hint">{when(a.at_ms)} · {lasted(a, now, ageWords)}</span>
                </div>
                <div class="buttons" role="group" aria-label={`Was it worth it? ${name}`}>
                  <button class="btn" type="button" aria-pressed={a.worth === true} aria-disabled={busy} onclick={() => void send(a.id, () => markAlert(a.id, true))}>Worth it</button>
                  <button class="btn" type="button" aria-pressed={a.worth === false} aria-disabled={busy} onclick={() => void send(a.id, () => markAlert(a.id, false))}>Not worth it</button>
                  {#if a.worth !== null}
                    <button class="btn btn-quiet" type="button" aria-disabled={busy} onclick={() => void send(a.id, () => markAlert(a.id, null))}>Undo</button>
                  {/if}
                </div>
                {#if refused === a.id}<p role="alert">That did not work. Try again.</p>{/if}
              </li>
            {/each}
          </ul>
        {/if}
      </section>
    {/if}

    <KoraDevices />

    <p class="foot"><a href="/kora?view=logs">What Kora noted in the logs</a></p>
  {/if}
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    max-width: 90ch;
  }

  h1,
  h2,
  p {
    margin: 0;
  }

  h2 {
    font-size: var(--fs-l);
    margin-bottom: var(--sp-2);
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .status,
  .row-box {
    padding: var(--sp-2) var(--sp-3);
    border-radius: var(--radius);
    background: var(--ink-2);
    border: 1px solid var(--line);
    overflow-wrap: anywhere;
  }

  .status {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    padding: var(--sp-3) var(--sp-4);
  }

  .status strong {
    font-size: 1.5rem;
    line-height: 1.2;
  }

  .fine {
    border-color: var(--up);
    border-left-width: 4px;
  }

  .status.fine strong {
    color: var(--up);
  }

  .trouble {
    border-color: var(--needs);
    border-left-width: 4px;
  }

  .status.trouble strong {
    color: var(--needs);
  }

  summary {
    display: block;
    min-height: 44px;
    cursor: pointer;
    list-style: none;
  }

  summary::-webkit-details-marker {
    display: none;
  }

  .title {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: var(--sp-2);
  }

  .chevron {
    display: inline-flex;
    flex: none;
    color: var(--text-dim);
  }

  details[open] .chevron {
    transform: rotate(90deg);
  }

  summary .hint,
  summary .first,
  .said strong,
  .said .hint {
    display: block;
  }

  details p {
    margin-top: var(--sp-2);
  }

  .alert {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
  }

  .picked {
    outline: 2px solid var(--live);
  }

  .buttons {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
    margin-top: var(--sp-1);
  }

  .btn[aria-pressed='true'] {
    border-color: currentColor;
    font-weight: 700;
    text-decoration: underline;
  }

  .retry {
    align-self: flex-start;
  }

  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .foot a {
    display: inline-flex;
    align-items: center;
    min-height: 44px;
  }
</style>
