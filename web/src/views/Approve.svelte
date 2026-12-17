<script lang="ts">
  // The physical OK page (Portal stage 11, G1). An agent proposed a change to
  // power equipment; it runs only if Flynn approves it here, on the iPhone set
  // up for approvals, with a fresh Face ID check bound to this exact change.
  //
  // What the page shows comes from the server's stored record, never from the
  // address: the address carries only the record id. "What will run" is the
  // plan's own operations (parsed by the server from the plan bytes the
  // signature is bound to). The agent's summary and safety case are shown
  // beside it, labelled as the agent's words, never in its place.
  import { onMount } from 'svelte';
  import { decide, openApproval, sayApprovalError, showValue } from '../lib/approvals';
  import { ApiFailure } from '../lib/api';
  import { refreshNeeds } from '../lib/needs.svelte';
  import { LOADED_PATH, route } from '../lib/router.svelte';
  import type { OpenedApprovalReply } from '../lib/types';

  type Phase =
    | { kind: 'loading' }
    | { kind: 'refused'; title: string; why: string }
    | { kind: 'open'; reply: OpenedApprovalReply; deadline: number }
    | { kind: 'done'; state: 'approved' | 'denied'; until: number | null };

  let phase = $state<Phase>({ kind: 'loading' });
  let busy = $state(false);
  let problem = $state('');
  let now = $state(Date.now());

  const when = new Intl.DateTimeFormat(undefined, { timeStyle: 'medium' });

  async function load(id: string) {
    try {
      const reply = await openApproval(id);
      // the window the server gave this opening, counted on this device
      const timeout = Math.max(reply.approve.publicKey.timeout, 0);
      phase = { kind: 'open', reply, deadline: Date.now() + timeout };
    } catch (e) {
      const code = e instanceof ApiFailure ? e.code : '';
      const title =
        code === 'not_approval_device'
          ? 'Open this on your iPhone'
          : code === 'expired'
            ? 'This request ran out of time'
            : code === 'wrong_state'
              ? 'Already decided'
              : code === 'not_found'
                ? 'No such request'
                : 'Cannot open this request';
      phase = { kind: 'refused', title, why: sayApprovalError(e) };
    }
  }

  onMount(() => {
    // reached in place (back, forward, after sign-in): load it as its own
    // document, so it runs under its own page rules
    if (!LOADED_PATH.startsWith('/approve/')) {
      location.reload();
      return;
    }
    const id = route.id;
    if (!id) {
      phase = { kind: 'refused', title: 'No such request', why: 'This address does not name a request.' };
    } else {
      void load(id);
    }
    const t = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(t);
  });

  const left = $derived(phase.kind === 'open' ? Math.max(0, Math.ceil((phase.deadline - now) / 1000)) : 0);
  const timedOut = $derived(phase.kind === 'open' && left === 0);

  async function run(which: 'approve' | 'deny') {
    if (phase.kind !== 'open') return;
    const { reply } = phase;
    busy = true;
    problem = '';
    try {
      const r = await decide(reply.approval.id, which, which === 'approve' ? reply.approve : reply.deny);
      phase = { kind: 'done', state: r.state, until: r.usable_until_ms };
      void refreshNeeds();
    } catch (e) {
      problem = sayApprovalError(e);
      if (e instanceof ApiFailure && ['expired', 'wrong_state', 'too_many_tries', 'not_approval_device'].includes(e.code)) {
        phase = { kind: 'refused', title: 'Nothing will run', why: problem };
        problem = '';
      }
    } finally {
      busy = false;
    }
  }
</script>

<div class="page">
  {#if phase.kind === 'loading'}
    <h1>Approve a power change</h1>
    <p class="hint" role="status">Loading the request</p>
  {:else if phase.kind === 'refused'}
    <h1>{phase.title}</h1>
    <p role="alert">{phase.why}</p>
  {:else if phase.kind === 'done'}
    <h1>{phase.state === 'approved' ? 'Approved' : 'Denied'}</h1>
    <p role="status">
      {#if phase.state === 'approved'}
        Approved for exactly this plan, once{phase.until ? `, until ${when.format(new Date(phase.until))}` : ''}.
        Any other plan is refused. Nothing has been sent to the device: the step that makes the change is not built yet.
      {:else}
        Nothing will run. The agent has been told no.
      {/if}
    </p>
  {:else}
    {@const a = phase.reply.approval}
    <h1>Approve a power change?</h1>
    <p class="time" role="timer" aria-live="off">
      {#if timedOut}
        Time is up. Nothing will run.
      {:else}
        {left} seconds left to decide
      {/if}
    </p>

    <section class="plan" aria-labelledby="h-plan">
      <h2 id="h-plan">What will run</h2>
      <p class="hint">From the plan itself (fingerprint {a.plan_short}). This is exactly what your Face ID approves.</p>
      <ol class="ops">
        {#each a.ops as op, i (i)}
          <li class="op">
            <p class="headline">
              <span class="device">{op.device}</span>
              <span class="action">{op.action}</span>
            </p>
            {#if op.setting !== null || op.to !== null}
              <p class="change">
                {#if op.setting !== null}<span class="setting">{op.setting}</span>{/if}
                {#if op.from !== null}<span class="from">{showValue(op.from)}</span><span aria-hidden="true">→</span>{/if}
                {#if op.to !== null}<span class="to" aria-label={`new value ${showValue(op.to)}`}>{showValue(op.to)}</span>{/if}
              </p>
            {/if}
            <dl class="args">
              {#each Object.entries(op.args) as [k, v] (k)}
                <dt>{k}</dt>
                <dd>{showValue(v)}</dd>
              {:else}
                <dt>arguments</dt>
                <dd>none</dd>
              {/each}
            </dl>
            <p class="hint">Reason in the plan: {op.why}</p>
          </li>
        {/each}
      </ol>
    </section>

    <section class="words" aria-labelledby="h-words">
      <h2 id="h-words">The agent's words</h2>
      <p class="hint">
        Written by {a.agent} ({a.model}). If these words and the plan above disagree, the plan is what runs: deny it.
      </p>
      <p class="summary">{a.summary}</p>
      <dl class="case">
        <dt>Equipment</dt>
        <dd>{a.case.equipment}</dd>
        <dt>Setting</dt>
        <dd>{a.case.setting}</dd>
        <dt>From</dt>
        <dd>{a.case.old_value}</dd>
        <dt>To</dt>
        <dd>{a.case.new_value}</dd>
        <dt>Why</dt>
        <dd class="para">{a.case.why}</dd>
        <dt>What could go wrong</dt>
        <dd class="para">{a.case.hazards}</dd>
        <dt>How to put it back</dt>
        <dd class="para">{a.case.rollback}</dd>
        <dt>Sources</dt>
        <dd>
          <ul class="cites">
            {#each a.case.citations as c, i (i)}<li>{c}</li>{/each}
          </ul>
        </dd>
      </dl>
    </section>

    {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
    <div class="decide">
      <button class="btn btn-primary" type="button" disabled={busy || timedOut} onclick={() => void run('approve')}>
        Approve with Face ID
      </button>
      <button class="btn btn-danger" type="button" disabled={busy || timedOut} onclick={() => void run('deny')}>
        Deny with Face ID
      </button>
    </div>
  {/if}
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    max-width: 70ch;
  }

  section {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    padding: var(--sp-4);
    background: var(--ink-2);
  }

  .plan {
    border-color: var(--needs);
  }

  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .time {
    color: var(--needs);
  }

  .problem {
    color: var(--needs);
    font-size: var(--fs-s);
  }

  .ops {
    margin: 0;
    padding-left: var(--sp-4);
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }

  .op {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
  }

  .headline,
  .change {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
    align-items: baseline;
    overflow-wrap: anywhere;
  }

  .device,
  .to {
    font-weight: 600;
  }

  .change {
    font-size: 1.25em;
  }

  .args,
  .case {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: var(--sp-1) var(--sp-3);
    margin: 0;
  }

  dt {
    color: var(--text-dim);
  }

  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .para {
    white-space: pre-line;
  }

  .cites {
    margin: 0;
    padding-left: var(--sp-4);
  }

  .decide {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-3);
  }

  .decide .btn {
    min-height: 48px;
    flex: 1 1 12rem;
  }
</style>
