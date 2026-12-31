<script lang="ts">
  // The Review stack (F-065.2): one stack of things nobody has verified yet,
  // one card at a time. Swipe right to confirm, left to reject, up to ask; or
  // use the three buttons (the same actions, FT-455) or the arrow keys. Only
  // unverified facts and proposals come here, never routine agent writes
  // (F-057.1). Every word on a card comes from the server and is shown as
  // text. The decision is recorded as Flynn on the Portal; this page never
  // names a writer.
  import { onMount } from 'svelte';
  import { registerActions } from '../lib/actions.svelte';
  import { ApiFailure } from '../lib/api';
  import { assetWord, writerWords } from '../lib/assets';
  import Empty from '../lib/Empty.svelte';
  import { itemHref, openItem } from '../lib/router.svelte';
  import { UNDO_MS, decide, getStack, undo, type Decision, type ReviewCard } from '../lib/review';
  import { status } from '../lib/status.svelte';
  import Toolbar from '../lib/Toolbar.svelte';

  /** How far a drag must go before it counts as a swipe, in CSS px. */
  const FAR = 96;

  let items = $state.raw<ReviewCard[]>([]);
  let loaded = $state(false);
  let failed = $state(false);
  let busy = $state(false);
  // a swipe that decided something: the card must not glide back from where it was let go
  // while the next one takes its place (it would sit off to the side for a moment)
  let settling = $state(false);
  let note = $state('');
  let message = $state('');
  let problem = $state('');
  let last = $state<{ receipt: string; text: string } | null>(null);

  // the drag in progress
  let drag = $state<{ x: number; y: number; id: number } | null>(null);
  let dx = $state(0);
  let dy = $state(0);

  const card = $derived<ReviewCard | undefined>(items[0]);
  const waiting = $derived(items.length);
  const askedCount = $derived(items.filter((c) => c.asked).length);

  // the newest answer wins: an older, slower one never overwrites it
  let seq = 0;
  async function load() {
    const mine = ++seq;
    try {
      const s = await getStack();
      if (mine !== seq) return;
      items = s.items;
      failed = false;
    } catch {
      // a 401 already sent the person to sign-in (api.ts); anything else is shown
      if (mine === seq) failed = true;
    } finally {
      if (mine === seq) loaded = true;
    }
  }

  const pct = (c: number) => `${Math.round(c * 100)}%`;

  function plainProblem(e: unknown, action: Decision | 'undo'): string {
    if (e instanceof ApiFailure) {
      if (e.status === 409) return 'It changed since you looked, so nothing was done. Showing the latest.';
      if (e.code === 'not_permitted') {
        return action === 'undo'
          ? 'That cannot be undone any more. Nothing changed.'
          : action === 'confirm'
            ? 'The ledger would not take that confirm: it confirms a guess only when it was assessed at 90% or more, or by the owner. Nothing changed. You can reject it, or ask for a better check.'
            : action === 'reject'
              ? 'The ledger would not take that reject. Nothing changed. You can ask about it instead.'
              : 'The ledger would not take that question. Nothing changed.';
      }
      if (e.code === 'illegal_state' || e.code === 'not_supported') return 'That cannot be undone any more. Nothing changed.';
      if (e.code === 'not_found') return 'That is already gone. Showing the latest.';
      return `The server said no (${e.status}). Nothing changed.`;
    }
    return 'Cannot reach the server. Nothing changed.';
  }

  async function act(action: Decision) {
    const c = card;
    if (!c || busy) return;
    busy = true;
    problem = '';
    message = '';
    try {
      const r = await decide(c, action, note);
      note = '';
      if (action === 'ask') {
        // it stays, last in line, until an agent answers by changing it
        items = [...items.slice(1), { ...c, asked: true }];
        last = null;
        message = `Asked about ${c.id}. It stays here, last in line, until an agent answers.`;
      } else {
        items = items.slice(1);
        last = r.receipt ? { receipt: r.receipt, text: `${action === 'confirm' ? 'Confirmed' : 'Rejected'} ${c.id}` } : null;
        message = `${action === 'confirm' ? 'Confirmed' : 'Rejected'} ${c.id}, ${c.title}.`;
      }
    } catch (e) {
      problem = plainProblem(e, action);
      if (e instanceof ApiFailure && e.status !== 422) await load();
    } finally {
      busy = false;
      settling = false;
    }
  }

  async function takeBack() {
    const l = last;
    if (!l || busy) return;
    busy = true;
    problem = '';
    message = '';
    try {
      await undo(l.receipt);
      last = null;
      message = `Undone: ${l.text}. It is back in the stack.`;
      await load();
    } catch (e) {
      last = null;
      problem = plainProblem(e, 'undo');
    } finally {
      busy = false;
    }
  }

  // the undo is offered for the server's window and then not at all
  $effect(() => {
    if (!last) return;
    const t = setTimeout(() => (last = null), UNDO_MS);
    return () => clearTimeout(t);
  });

  // ---- the swipe ----

  const lean = $derived.by<Decision | null>(() => {
    if (!drag) return null;
    if (Math.abs(dx) >= Math.abs(dy)) return dx > FAR ? 'confirm' : dx < -FAR ? 'reject' : null;
    return dy < -FAR ? 'ask' : null;
  });

  function down(e: PointerEvent) {
    if (busy || e.button !== 0 || !card) return;
    // a tap on a button or the note field is not the start of a drag
    if ((e.target as HTMLElement).closest('button, input, textarea, a')) return;
    drag = { x: e.clientX, y: e.clientY, id: e.pointerId };
    dx = 0;
    dy = 0;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }

  function move(e: PointerEvent) {
    if (!drag || e.pointerId !== drag.id) return;
    dx = e.clientX - drag.x;
    dy = e.clientY - drag.y;
  }

  function release(e: PointerEvent, cancelled: boolean) {
    if (!drag || e.pointerId !== drag.id) return;
    const go = cancelled ? null : lean;
    drag = null;
    dx = 0;
    dy = 0;
    if (go) {
      settling = true;
      void act(go);
    }
  }

  // arrow keys, when nothing is being typed: right confirm, left reject, up ask
  function key(e: KeyboardEvent) {
    if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
    const t = e.target as HTMLElement | null;
    if (t?.closest('input, textarea, select, button, a, [contenteditable]')) return;
    if (document.querySelector('dialog[open]')) return;
    const a: Decision | null = e.key === 'ArrowRight' ? 'confirm' : e.key === 'ArrowLeft' ? 'reject' : e.key === 'ArrowUp' ? 'ask' : null;
    if (!a || !card) return;
    e.preventDefault();
    void act(a);
  }

  onMount(() => {
    void load();
    const stop = registerActions([
      { id: 'review.reject', label: 'Reject', shortcut: 'n', touch: 'button', enabled: () => !!card, run: () => act('reject') },
      { id: 'review.ask', label: 'Ask', shortcut: 'a', touch: 'button', enabled: () => !!card, run: () => act('ask') },
      { id: 'review.confirm', label: 'Confirm', shortcut: 'y', touch: 'button', enabled: () => !!card, run: () => act('confirm') },
      { id: 'review.undo', label: 'Undo', shortcut: 'u', touch: 'button', enabled: () => !!last, run: takeBack },
    ]);
    return stop;
  });

  // a change notice on the stream: look again shortly (one look for a burst),
  // and never while a decision or a drag is in flight
  $effect(() => {
    const s = status.lastSeq;
    if (s === null) return;
    const t = setTimeout(() => {
      if (!busy && !drag) void load();
    }, 800);
    return () => clearTimeout(t);
  });
</script>

<svelte:window onkeydown={key} />

<div class="page">
  <h1>Review</h1>

  {#if !loaded}
    <p class="dim">Loading</p>
  {:else if failed && !card}
    <Empty title="Cannot load the stack" why="The server did not answer. Nothing was changed." />
    <div>
      <button class="btn" type="button" onclick={() => void load()}>Try again</button>
    </div>
  {:else if !card}
    <Empty
      title="Nothing to review"
      why="There are no unconfirmed assets, AI guesses or proposals. When an agent suggests something, it shows up here."
    />
  {:else}
    <p class="count" data-count={waiting}>
      {waiting} not confirmed yet{askedCount ? `, ${askedCount} asked and waiting for an answer` : ''}
    </p>

    <!-- The pointer handlers are the swipe. They are an extra: the three buttons
         and the arrow keys do the same, so this wrapper is not a control. -->
    <div
      class="stage"
      role="presentation"
      onpointerdown={down}
      onpointermove={move}
      onpointerup={(e) => release(e, false)}
      onpointercancel={(e) => release(e, true)}
    >
      <article
        class="card"
        class:lean-confirm={lean === 'confirm'}
        class:lean-reject={lean === 'reject'}
        class:lean-ask={lean === 'ask'}
        class:dragging={drag !== null || settling}
        data-card={card.id}
        style:transform={drag ? `translate(${dx}px, ${dy}px) rotate(${dx / 24}deg)` : undefined}
        aria-labelledby="card-title"
      >
        <header>
          <span class="chip">{card.kind}</span>
          <span class="chip guess">Not confirmed</span>
          {#if card.asked}<span class="chip asked">Asked, waiting for an answer</span>{/if}
          <a class="id" href={itemHref(card.id)} onclick={(e) => openItem(e, card.id)}>{card.id}</a>
        </header>
        <h2 id="card-title">{card.title}</h2>
        {#if card.facts.length}
          <dl>
            {#each card.facts as f (f.label)}
              <dt>{f.label}</dt>
              <dd>{card.kind === 'asset' && (f.label === 'Type' || f.label === 'Lifecycle') ? assetWord(f.value) : f.value}</dd>
            {/each}
          </dl>
        {/if}
        {#if card.note}<p class="body">{card.note}</p>{/if}
        <p class="prov">
          Proposed by {writerWords(card.proposed_by)}.
          {#if card.confidence !== null}
            Assessed {pct(card.confidence)} sure{card.assessed_by ? ` by ${card.assessed_by}` : ''}{card.why ? `: ${card.why}` : '.'}
          {:else}
            Nobody has assessed how sure this is.
          {/if}
        </p>
        <span class="stamp stamp-confirm" aria-hidden="true">Confirm</span>
        <span class="stamp stamp-reject" aria-hidden="true">Reject</span>
        <span class="stamp stamp-ask" aria-hidden="true">Ask</span>
      </article>
    </div>

    <label class="field">
      <span>Note, optional: a reason if you reject, a question if you ask</span>
      <input type="text" maxlength="300" bind:value={note} autocomplete="off" />
    </label>

    <Toolbar
      label="Decide on this card"
      ids={['review.reject', 'review.ask', 'review.confirm', 'review.undo']}
      primary={['review.confirm']}
      {busy}
    />
    <p class="how dim">Swipe right to confirm, left to reject, up to ask. Or use the buttons, or the arrow keys.</p>
  {/if}

  {#if last && !card}
    <div>
      <button class="btn" type="button" data-action="review.undo" disabled={busy} onclick={() => void takeBack()}>Undo</button>
    </div>
  {/if}

  <p class="msg" role="status" aria-live="polite">{message}</p>
  {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    max-width: 60ch;
  }

  .dim {
    color: var(--text-dim);
  }

  .count {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .stage {
    /* the swipe needs every direction, so the browser must not scroll or zoom from a drag here */
    touch-action: none;
    user-select: none;
  }

  .card {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    padding: var(--sp-5);
    border-radius: var(--radius);
    border: 1px solid var(--line-strong);
    background: var(--ink-2);
    transition:
      transform var(--t-med) var(--ease),
      border-color var(--t-fast) var(--ease);
  }

  .card.dragging {
    transition: none;
    cursor: grabbing;
  }

  .card.lean-confirm {
    border-color: var(--up);
  }

  .card.lean-reject {
    border-color: var(--down);
  }

  .card.lean-ask {
    border-color: var(--needs);
  }

  header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  .chip {
    font-size: 12px;
    padding: 2px 8px;
    border-radius: 999px;
    border: 1px solid var(--line-strong);
    color: var(--text-dim);
  }

  .chip.guess {
    border-style: dashed;
    color: var(--needs);
  }

  .chip.asked {
    color: var(--live);
  }

  .id {
    display: inline-flex;
    align-items: center;
    min-width: 44px;
    min-height: 44px;
    justify-content: flex-end;
    margin-left: auto;
    font-family: var(--font-mono);
    font-size: 12px;
  }

  dl {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: var(--sp-1) var(--sp-4);
    margin: 0;
  }

  dt {
    color: var(--text-dim);
  }

  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .body {
    overflow-wrap: anywhere;
  }

  .prov {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .stamp {
    position: absolute;
    top: var(--sp-4);
    right: var(--sp-4);
    padding: 2px 10px;
    border-radius: var(--radius-s);
    border: 2px solid currentColor;
    font-weight: 700;
    text-transform: uppercase;
    opacity: 0;
    pointer-events: none;
  }

  .stamp-confirm {
    color: var(--up);
  }

  .stamp-reject {
    color: var(--down);
  }

  .stamp-ask {
    color: var(--needs);
  }

  .lean-confirm .stamp-confirm,
  .lean-reject .stamp-reject,
  .lean-ask .stamp-ask {
    opacity: 1;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  input {
    min-height: 44px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-2);
    /* 16px so iOS does not zoom on focus */
    font-size: 16px;
  }

  .how {
    font-size: var(--fs-s);
  }

  .msg {
    min-height: 1.4em;
    color: var(--text-dim);
  }

  .problem {
    color: var(--down);
  }
</style>
