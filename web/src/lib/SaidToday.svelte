<script lang="ts">
  // "Said today" (FT-1913, design 5.4): what agents recorded the signed-in
  // person as saying, newest first, each with yes or wrong, and one tap for
  // all of them. An unanswered one stays until judged; a standing answer can
  // only be marked wrong. Long words or a long
  // question are folded, and the line takes no yes until opened. One the
  // server blocks (characters he cannot see) takes none. "Yes to all" sends
  // only lines that have been on the screen long enough to read.
  // A tap sends the hash of what was shown, so changed text is not confirmed. Signed in is enough: no passkey prompt. A yes or a
  // wrong is one ordinary command; a try with no clear answer is sent again
  // with the same key, so it is written once. Nothing is shown that the server
  // did not send (RL-16). Text is always text.
  import { SvelteMap } from 'svelte/reactivity';
  import { onMount } from 'svelte';
  import { ApiFailure, Unconfirmed, confirmed, getJson, postJson } from './api';
  import { status } from './status.svelte';

  interface Question {
    n: number;
    q: string;
    rec: string;
    choice: string;
  }

  interface Row {
    comment: string;
    item: string;
    title: string | null;
    said_at: string;
    label: string;
    words: string;
    hash: string;
    qs?: Question[];
    blocked?: string;
  }

  interface Day {
    day: string;
    total: number;
    open: number;
    more: boolean;
    rows: Row[];
  }

  type Op = 'confirm_said' | 'dispute_said';

  let data = $state<Day | null>(null);
  let failed = $state(false);
  let sending = $state(false);
  let problem = $state('');

  // the newest answer wins: an older, slower one never overwrites it
  let seq = 0;
  /** How long a line is on the screen before "Yes to all" takes it. */
  const SETTLE_MS = 3000;
  /** When each line, as it reads now, came onto the screen. */
  const arrived = new SvelteMap<string, number>();
  const seenKey = (r: Row) => `${r.comment} ${r.hash}`;
  let now = $state(0);
  let settling: ReturnType<typeof setTimeout> | undefined;

  function stamp(rows: Row[]) {
    // a hidden page shows nobody anything
    if (document.visibilityState !== 'visible') return;
    const at = performance.now();
    const fresh = rows.filter((r) => !arrived.has(seenKey(r)));
    if (fresh.length === 0) return;
    for (const r of fresh) arrived.set(seenKey(r), at);
    clearTimeout(settling);
    settling = setTimeout(() => (now = performance.now()), SETTLE_MS + 50);
  }

  /** The key of a send with no clear answer yet, by what it would write. */
  const keys = new SvelteMap<string, string>();

  async function load() {
    const mine = ++seq;
    try {
      const r = await getJson<Day>('/said');
      if (mine !== seq) return;
      data = r;
      failed = false;
      stamp(r.rows);
    } catch {
      // a 401 already sent the person to sign-in (api.ts)
      if (mine === seq) failed = true;
    }
  }

  async function send(op: Op, rows: Row[]) {
    if (sending || rows.length === 0) return;
    sending = true;
    problem = '';
    const ops = rows.map((r) => ({ op, to: r.comment, hash: r.hash }));
    const what = JSON.stringify(ops);
    const key = keys.get(what) ?? `portal-said-${crypto.randomUUID()}`;
    keys.set(what, key);
    try {
      await confirmed(
        postJson('/command', {
          v: 1,
          mode: 'apply',
          ops,
          idempotency_key: key,
        }),
      );
      keys.delete(what);
    } catch (e) {
      if (e instanceof Unconfirmed) {
        problem = 'No clear answer. Tap again: it is only saved once.';
      } else {
        keys.delete(what);
        problem = e instanceof ApiFailure && e.detail ? `Not saved: ${e.detail}` : 'Not saved.';
      }
    }
    await load();
    sending = false;
  }

  onMount(() => {
    void load();
    const onVisible = () => {
      if (document.visibilityState !== 'visible') return;
      // back from elsewhere: every line is read afresh
      arrived.clear();
      void load();
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      document.removeEventListener('visibilitychange', onVisible);
      clearTimeout(settling);
    };
  });

  // a change notice on the stream: look again shortly (one look for a burst)
  $effect(() => {
    if (status.lastSeq === null) return;
    const t = setTimeout(() => void load(), 800);
    return () => clearTimeout(t);
  });

  const unanswered = (r: Row) => r.label === 'relayed' || r.label === 'relayed_form_yes';
  /** Only a row he answered himself takes no tap. */
  const judged = (r: Row) => r.label !== 'owner';
  /** The rows opened with "Show all", by the hash of the text opened. */
  let opened = $state<Record<string, boolean>>({});
  const long = (words: string) => words.length > 280 || words.split('\n').length > 6;
  /** Folded text has not been read: it takes no yes, alone or with the others. */
  const folded = (r: Row) => !opened[r.hash] && (long(r.words) || (r.qs ?? []).some((q) => long(q.q)));
  const preview = (text: string) => (long(text) ? `${text.split('\n').slice(0, 6).join('\n').slice(0, 280)}…` : text);
  const settled = (r: Row) => now - (arrived.get(seenKey(r)) ?? Infinity) >= SETTLE_MS;
  const open = $derived((data?.rows ?? []).filter((r) => unanswered(r) && !r.blocked && !folded(r) && settled(r)));

  /** "17:29", with the day too when it was not said today. */
  const when = (at: string, day: string) => (at.startsWith(day) ? at.slice(11) : at.slice(5).replace('T', ' '));
  const advised = (q: Question) => (q.rec === 'none' ? '' : q.rec === q.choice ? 'as advised' : `advised ${q.rec}`);
</script>

<section class="said" aria-labelledby="said-h" data-testid="said">
  <div class="head">
    <h2 id="said-h">Said today</h2>
    {#if open.length > 1}
      <button class="btn btn-primary" type="button" data-testid="said-all" disabled={sending} onclick={() => void send('confirm_said', open)}>
        Yes to all {open.length}
      </button>
    {/if}
  </div>

  {#if problem}<p class="problem" role="alert">{problem}</p>{/if}

  {#if failed}
    <p class="problem" role="alert">{data ? 'Cannot read the latest. This may be out of date.' : 'Cannot load what was said.'}</p>
    <button class="btn" type="button" onclick={() => void load()}>Try again</button>
  {/if}

  {#if !data}
    {#if !failed}<p class="dim" role="status">Loading</p>{/if}
  {:else if data.rows.length === 0}
    <p class="dim">Nothing to check.</p>
  {:else}
    <ul>
      {#each data.rows as r (r.comment)}
        <li data-said={r.comment} data-label={r.label}>
          <p class="dim">
            {when(r.said_at, data.day)} · <a href={`/i/${r.item}`}>{r.item}</a>
            {#if r.title}{r.title}{/if}
          </p>
          {#each r.qs ?? [] as q (q.n)}
            <p class="q">{folded(r) ? preview(q.q) : q.q} <strong>{q.choice}</strong> {#if advised(q)}<span class="dim">({advised(q)})</span>{/if}</p>
          {/each}
          {#if r.words}<p class="words">“{folded(r) ? preview(r.words) : r.words}”</p>{/if}
          {#if r.blocked}<p class="problem">{r.blocked}</p>{/if}
          {#if folded(r)}
            <button class="btn" type="button" onclick={() => (opened[r.hash] = true)}>Show all</button>
          {/if}
          {#if judged(r)}
            <div class="taps">
              {#if r.label === 'standing'}
                <span class="dim">Covered by a standing yes</span>
              {:else if !r.blocked || r.label === 'owner_confirmed'}
                <button class="btn" type="button" aria-pressed={r.label === 'owner_confirmed'} disabled={sending || folded(r) || r.label === 'owner_confirmed'} onclick={() => void send('confirm_said', [r])}>
                  {r.label === 'owner_confirmed' ? 'Confirmed' : 'Yes, I said that'}
                </button>
              {/if}
              <button class="btn" class:btn-danger={r.label === 'disputed'} type="button" aria-pressed={r.label === 'disputed'} disabled={sending || r.label === 'disputed'} onclick={() => void send('dispute_said', [r])}>
                {r.label === 'disputed' ? 'Marked wrong' : 'Wrong'}
              </button>
            </div>
          {/if}
        </li>
      {/each}
    </ul>
    {#if data.more}
      <p class="dim">{data.total - data.rows.length} more are not shown yet.</p>
    {/if}
  {/if}
</section>

<style>
  .said {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .head,
  .taps {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  .head {
    justify-content: space-between;
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  li {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    padding: var(--sp-3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
    overflow-wrap: anywhere;
  }

  .dim {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .words {
    color: var(--text-dim);
    white-space: pre-wrap;
  }

  .problem {
    color: var(--needs);
  }
</style>
