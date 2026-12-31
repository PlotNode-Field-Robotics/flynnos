<script lang="ts">
  // Recent changes: the status updates first (FT-677), a dated log of what was
  // done, newest first. Below it, closed until asked for, every raw change set
  // of the last day (stage 5): who, when, why and how many items, with one
  // Undo button where the server says undo is allowed. Where it is not, the
  // plain reason is shown instead (too late, someone else's change, already
  // undone). The page decides nothing: the server's list says what may be
  // undone, and an undo that no longer matches what was listed is refused with
  // a message and the list is read again.
  import Linked from '../lib/Linked.svelte';
  import { onMount } from 'svelte';
  import { registerActions } from '../lib/actions.svelte';
  import { ApiFailure } from '../lib/api';
  import { sayError } from '../lib/auth';
  import { getChanges, sayWho, undoChange, type ChangeRow, type ChangesResponse } from '../lib/changes';
  import Empty from '../lib/Empty.svelte';
  import { ago } from '../lib/greeting';
  import { status } from '../lib/status.svelte';
  import StatusTimeline from '../lib/StatusTimeline.svelte';
  import { getStatusUpdates, merge, type StatusPage } from '../lib/statusUpdates';
  import Toolbar from '../lib/Toolbar.svelte';

  let log = $state<StatusPage | null>(null);
  let logFailed = $state(false);
  let olderBusy = $state(false);
  let olderFailed = $state(false);

  /** The raw section is open: only then is its list read. */
  let raw = $state(false);
  let list = $state<ChangesResponse | null>(null);
  let loadFailed = $state(false);
  let busy = $state<string | null>(null);
  let note = $state('');
  let problem = $state('');

  const when = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

  // the newest answer wins: an older, slower one never overwrites it
  let seq = 0;

  let logSeq = 0;

  async function loadLog() {
    const mine = ++logSeq;
    try {
      const p = await getStatusUpdates(null, log?.updates.length);
      if (mine !== logSeq) return;
      log = merge(log, p, false);
      logFailed = false;
    } catch {
      if (mine === logSeq) logFailed = true;
    }
  }

  async function older() {
    if (olderBusy || !log?.next) return;
    olderBusy = true;
    olderFailed = false;
    try {
      log = merge(log, await getStatusUpdates(log.next), true);
    } catch {
      olderFailed = true;
    } finally {
      olderBusy = false;
    }
  }

  const refresh = () => Promise.all([loadLog(), raw ? load() : undefined]);

  async function load() {
    const mine = ++seq;
    try {
      const l = await getChanges();
      if (mine !== seq) return;
      list = l;
      loadFailed = false;
    } catch {
      // a 401 already sent the person to sign-in (api.ts); anything else is shown
      if (mine === seq) loadFailed = true;
    }
  }

  function sayUndo(e: unknown): string {
    if (e instanceof ApiFailure && e.detail) return e.detail;
    if (e instanceof ApiFailure && e.status === 409) {
      return 'That change could not be undone because something it touched has changed since. Nothing was undone.';
    }
    return sayError(e);
  }

  async function undo(c: ChangeRow) {
    if (busy) return;
    busy = c.receipt;
    note = '';
    problem = '';
    try {
      await undoChange(c.receipt, c.v);
      note = `Undone: ${c.receipt}. The undo is recorded as a change by you.`;
    } catch (e) {
      problem = sayUndo(e);
    } finally {
      busy = null;
      // success or refusal, look again: the list is what is true now
      await load();
    }
  }

  onMount(() => {
    void refresh();
    const stop = registerActions([
      {
        id: 'changes.refresh',
        label: 'Refresh changes',
        touch: 'button',
        run: async () => void (await refresh()),
      },
    ]);
    // the clock behind "can be undone for" and the window: a slow look, so a
    // change that has just gone past the window says "too late"
    const tick = setInterval(() => {
      if (document.visibilityState === 'visible') void refresh();
    }, 30_000);
    return () => {
      stop();
      clearInterval(tick);
    };
  });

  // a change notice on the stream: look again shortly (one look for a burst)
  $effect(() => {
    const s = status.lastSeq;
    if (s === null) return;
    const t = setTimeout(() => void refresh(), 800);
    return () => clearTimeout(t);
  });

  const mins = (s: number) => {
    const m = Math.max(1, Math.ceil(s / 60));
    return `${m} minute${m === 1 ? '' : 's'}`;
  };

  const items = (c: ChangeRow) =>
    `${c.items.count} item${c.items.count === 1 ? '' : 's'}` +
    (c.items.sample.length
      ? `: ${c.items.sample.map((i) => (i.title ? `${i.id} ${i.title}` : i.id)).join(', ')}${c.items.count > c.items.sample.length ? ', ...' : ''}`
      : '');
</script>

<div class="page">
  <h1>Recent changes</h1>
  <Toolbar label="Recent changes actions" ids={['changes.refresh']} busy={busy !== null} />

  <section class="updates" aria-labelledby="updates-h">
    <h2 id="updates-h">Status updates</h2>
    {#if !log}
      {#if logFailed}
        <Empty title="Could not load the status updates" why="The server did not answer. Try Refresh changes." />
      {:else}
        <p class="quiet">Loading</p>
      {/if}
    {:else}
      {#if logFailed}<p class="problem" role="alert">The updates may be out of date: the last refresh failed.</p>{/if}
      {#if log.updates.length === 0}
        <Empty
          title="No status updates yet"
          why="This is the log of what got done, newest first. Say &quot;update status&quot; to Claude and it writes the first one."
        />
      {:else}
        <StatusTimeline page={log} busy={olderBusy} onolder={() => void older()} />
        {#if olderFailed}<p class="problem" role="alert">The older updates did not load. Try again.</p>{/if}
      {/if}
    {/if}
  </section>

  <details
    class="raw"
    data-testid="raw"
    ontoggle={(e) => {
      raw = e.currentTarget.open;
      if (raw) void load();
    }}
  >
    <summary>Every change (raw)</summary>
    <div class="rawbody">
      <p class="hint">
        Each row is one batch of changes. You can undo a change within
        {list ? mins(list.window_s) : '15 minutes'} of it being made; an undo is recorded as a change too.
      </p>
      <div class="msg" role="status" aria-live="polite" data-testid="note">{note}</div>
      {#if problem}<p class="problem" role="alert" data-testid="problem">{problem}</p>{/if}

      {#if loadFailed && !list}
        <Empty title="Could not load recent changes" why="The server did not answer the list. Try Refresh changes." />
      {:else if !list}
        <p class="quiet">Loading</p>
      {:else if list.changes.length === 0}
        <Empty title="No recent changes" why="Nothing was changed in the last day." />
      {:else}
        {#if loadFailed}<p class="problem" role="alert">The list may be out of date: the last refresh failed.</p>{/if}
        <ul class="changes" aria-label="Recent changes">
          {#each list.changes as c (c.receipt)}
            <li class="change" data-testid="change" data-receipt={c.receipt}>
              <div class="head">
                <span class="who">{sayWho(c.who)}</span>
                <span class="rc">{c.receipt}</span>
                <time datetime={new Date(c.at_ms).toISOString()} title={when.format(new Date(c.at_ms))}>{ago(c.age_s)}</time>
              </div>
              <p class="why" data-testid="why">{c.why ?? 'No reason was recorded.'}</p>
              <p class="what">
                <Linked text={items(c)} />{c.actions.length ? ` (${c.actions.join(', ')})` : ''}
              </p>
              {#if c.undoes.length}<p class="tag">Undid {c.undoes.join(', ')}</p>{/if}
              {#if c.undone_by}<p class="tag">Undone by {c.undone_by}</p>{/if}
              {#if c.undo.allowed}
                <div class="row">
                  <button
                    class="btn btn-primary"
                    type="button"
                    data-testid="undo"
                    disabled={busy !== null}
                    aria-label={`Undo ${c.receipt}`}
                    onclick={() => void undo(c)}
                  >
                    {busy === c.receipt ? 'Undoing' : 'Undo'}
                  </button>
                  <span class="quiet">can be undone for {mins(c.undo.expires_in_s)} more</span>
                </div>
              {:else}
                <p class="cant" data-testid="cant" data-code={c.undo.code}>
                  {#if c.undo.code === 'too_late'}<strong>Too late.</strong>{/if}
                  {c.undo.reason}
                </p>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  </details>
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    max-width: 80ch;
  }

  .hint,
  .quiet {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  h2 {
    margin: 0;
    font-size: var(--fs-l);
  }

  .updates,
  .rawbody {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    min-width: 0;
  }

  .raw {
    margin-top: var(--sp-4);
    border-top: 1px solid var(--line);
  }

  summary {
    min-height: 44px;
    display: list-item;
    padding: var(--sp-3) 0;
    cursor: pointer;
    color: var(--text-dim);
  }

  .msg {
    color: var(--up);
    font-size: var(--fs-s);
  }

  .problem {
    color: var(--needs);
    font-size: var(--fs-s);
  }

  .changes {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .change {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    padding: var(--sp-3) var(--sp-4);
    border-radius: var(--radius);
    background: var(--ink-2);
    border: 1px solid var(--line);
  }

  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--sp-3);
  }

  .who {
    font-weight: 600;
  }

  .rc,
  time {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .why {
    margin: 0;
  }

  .what,
  .tag,
  .cant {
    margin: 0;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .cant strong {
    color: var(--needs);
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-3);
    margin-top: var(--sp-1);
  }
</style>
