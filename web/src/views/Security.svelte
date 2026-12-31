<script lang="ts">
  // Security: the passkeys, the signed-in sessions, the agent tokens and the
  // Chrome extension's tokens, with what each last did. Removing a passkey or
  // an agent token needs a fresh passkey check (one check, used up by that one
  // change). Signing out, ending a session and ending an extension token need
  // none (they only take access away). No secret is ever shown: the server sends labels and
  // short ids only.
  import { onMount } from 'svelte';
  import { registerActions } from '../lib/actions.svelte';
  import { ApiFailure, confirmed, Unconfirmed } from '../lib/api';
  import {
    addPasskey,
    revokeAllExtTokens,
    revokeExtToken,
    revokePasskey,
    revokeSession,
    revokeToken,
    sayError,
    securityPage,
    signOut,
    signOutEverywhere,
  } from '../lib/auth';
  import { clearQueue, openQueue, queue } from '../lib/captureQueue.svelte';
  import { clearSignedOut, noteSignOutOnPurpose } from '../lib/deviceClear.svelte';
  import { keptCounts, wipeMarks } from '../lib/markHook';
  import { dropHeldDraft } from '../lib/notes';
  import { signedOutNow, status } from '../lib/status.svelte';
  import Toolbar from '../lib/Toolbar.svelte';
  import type { SecurityPage } from '../lib/types';
  import { clearHomeZone } from '../lib/zone';

  class NameMissing extends Error {}

  type Pending =
    | { kind: 'passkey' | 'token' | 'session'; id: string }
    | { kind: 'everywhere' }
    | { kind: 'signout' }
    | { kind: 'add' }
    | null;

  let page = $state<SecurityPage | null>(null);
  let loadFailed = $state(false);
  let busy = $state(false);
  let note = $state('');
  let problem = $state('');
  let pending = $state<Pending>(null);
  let newLabel = $state('This device');

  const when = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });
  const at = (ms: number | null) => (ms ? when.format(new Date(ms)) : 'never');

  async function load() {
    try {
      page = await securityPage();
      loadFailed = false;
    } catch {
      // a 401 already sent the person to sign-in (api.ts); anything else is shown
      loadFailed = true;
    }
  }

  onMount(() => {
    void load();
    return registerActions([
      {
        id: 'security.add-passkey',
        label: 'Add a passkey',
        touch: 'button',
        run: () => ask({ kind: 'add' }),
      },
      {
        id: 'security.sign-out',
        label: 'Sign out',
        touch: 'button',
        run: async () => {
          // captures that never reached the server live only on this device:
          // signing out drops them, so ask first
          // (and marks and notes, which the disk is asked about)
          await count();
          if (unsent() > 0) ask({ kind: 'signout' });
          else await doSignOut();
        },
      },
      {
        id: 'security.sign-out-everywhere',
        label: 'Sign out everywhere',
        touch: 'button',
        run: async () => {
          await count();
          ask({ kind: 'everywhere' });
        },
      },
    ]);
  });

  /** What was never sent from this device, counted when the question is asked (the disk is the truth). */
  let kept = $state({ marks: 0, notes: 0 });
  async function count() {
    await openQueue();
    kept = await keptCounts();
  }
  const unsent = () => queue.items.length + kept.marks + kept.notes;
  const lost = () => {
    const n = queue.items.length;
    const parts = [
      n > 0 ? `${n} unsent ${n === 1 ? 'capture' : 'captures'}` : '',
      kept.marks > 0 ? `${kept.marks} unsent mark ${kept.marks === 1 ? 'change' : 'changes'}` : '',
      kept.notes > 0 ? `${kept.notes} unsent ${kept.notes === 1 ? 'note' : 'notes'}` : '',
    ].filter((x) => x !== '');
    return parts.length > 1 ? `${parts.slice(0, -1).join(', ')} and ${parts.at(-1)}` : (parts[0] ?? '');
  };

  /**
   * The server has ended this session: leave now. Asking it again could fail,
   * and the app would stay signed in with its copies on the device.
   */
  function leave() {
    // already there when the server's "sign in" answer got here first
    const already = status.auth === 'signed_out';
    noteSignOutOnPurpose();
    signedOutNow();
    if (already) void clearSignedOut();
    dropHeldDraft();
    clearHomeZone();
    // not awaited: the page must not wait on the disk
    void clearQueue();
    wipeMarks(true);
  }

  /**
   * Ask the server to sign out, and leave once it has. No clear answer is not
   * one: it is said, and a second try that finds the session already gone
   * still does everything the person asked for.
   */
  async function endSession(call: () => Promise<unknown>) {
    try {
      await confirmed(call());
    } catch (e) {
      if (!(e instanceof ApiFailure && e.status === 401)) throw e;
    }
    leave();
  }

  const doSignOut = () => step('Signed out.', () => endSession(signOut));

  function ask(p: Pending) {
    problem = '';
    note = '';
    pending = p;
  }

  /** Run one change: show a plain result, reload the lists. */
  async function step(done: string, work: () => Promise<void>) {
    busy = true;
    problem = '';
    note = '';
    try {
      await work();
      note = done;
      pending = null;
      await load();
    } catch (e) {
      problem =
        e instanceof NameMissing
          ? 'Give the new device a name first.'
          : e instanceof Unconfirmed
            ? 'The sign-out could not be confirmed, so this device may still be signed in. Try again.'
            : sayError(e);
    } finally {
      busy = false;
    }
  }

  const runPending = () =>
    pending &&
    step('Done.', async () => {
      const p = pending;
      if (!p) return;
      if (p.kind === 'passkey') await revokePasskey(p.id);
      else if (p.kind === 'token') await revokeToken(p.id);
      else if (p.kind === 'session') await revokeSession(p.id);
      else if (p.kind === 'add') {
        const name = newLabel.trim();
        if (!name) throw new NameMissing();
        await addPasskey(name);
      }
      else await endSession(p.kind === 'signout' ? signOut : signOutEverywhere);
    });

  const is = (kind: 'passkey' | 'token' | 'session', id: string) =>
    pending !== null && 'id' in pending && pending.kind === kind && pending.id === id;
</script>

<div class="page">
  <h1>Security</h1>
  <Toolbar
    label="Security actions"
    ids={['security.add-passkey', 'security.sign-out', 'security.sign-out-everywhere']}
    {busy}
  />

  <div class="msg" role="status" aria-live="polite">{note}</div>
  {#if problem}<p class="problem" role="alert">{problem}</p>{/if}

  {#if pending && (pending.kind === 'add' || pending.kind === 'everywhere' || pending.kind === 'signout')}
    <section class="confirm" aria-label="Confirm">
      {#if pending.kind === 'add'}
        <label class="field">
          <span>Name the new device</span>
          <input type="text" bind:value={newLabel} maxlength="40" autocomplete="off" />
        </label>
        <p class="hint">You are asked twice. First to check it is you, with a passkey you already have (on a tablet or computer without one, use your phone). Then to make the new passkey: Face ID, Touch ID, a fingerprint or a security key.</p>
        <div class="toolbar">
          <button class="btn btn-primary" type="button" disabled={busy} onclick={runPending}>
            Add the passkey
          </button>
          <button class="btn btn-quiet" type="button" disabled={busy} onclick={() => (pending = null)}>Cancel</button>
        </div>
      {:else if pending.kind === 'signout'}
        <p role="alert">
          {lost()} will be lost. They have not reached the server and are kept only on this device.
        </p>
        <div class="toolbar">
          <button class="btn btn-danger" type="button" disabled={busy} onclick={runPending}>
            Sign out and lose them
          </button>
          <button class="btn btn-quiet" type="button" disabled={busy} onclick={() => (pending = null)}>Cancel</button>
        </div>
      {:else}
        <p>Every signed-in device, including this one, is signed out. Passkeys stay.</p>
        {#if unsent() > 0}
          <p role="alert">{lost()} on this device will be lost.</p>
        {/if}
        <div class="toolbar">
          <button class="btn btn-danger" type="button" disabled={busy} onclick={runPending}>
            Yes, sign out everywhere
          </button>
          <button class="btn btn-quiet" type="button" disabled={busy} onclick={() => (pending = null)}>Cancel</button>
        </div>
      {/if}
    </section>
  {/if}

  {#if loadFailed}
    <p class="problem" role="alert">Cannot load this page. Check the connection and open it again.</p>
  {:else if !page}
    <p class="hint" role="status">Loading</p>
  {:else}
    <section aria-labelledby="h-passkeys">
      <h2 id="h-passkeys">Passkeys</h2>
      <ul class="rows">
        {#each page.passkeys as p (p.id)}
          <li>
            <div class="what">
              <span class="name">{p.label || 'Unnamed passkey'}</span>
              <span class="hint">Added {at(p.created)} · last used {at(p.last_used)}{p.backup_eligible ? ' · synced' : ''}</span>
            </div>
            {#if is('passkey', p.id)}
              <button class="btn btn-danger" type="button" disabled={busy} onclick={runPending}>
                Remove with a passkey check
              </button>
              <button class="btn btn-quiet" type="button" disabled={busy} onclick={() => (pending = null)}>Cancel</button>
            {:else}
              <button
                class="btn"
                type="button"
                aria-label={`Remove passkey ${p.label || 'Unnamed passkey'}`}
                disabled={busy}
                onclick={() => ask({ kind: 'passkey', id: p.id })}
              >
                Remove
              </button>
            {/if}
          </li>
        {:else}
          <li class="hint">No passkeys.</li>
        {/each}
      </ul>
    </section>

    <section aria-labelledby="h-sessions">
      <h2 id="h-sessions">Signed in now</h2>
      <ul class="rows">
        {#each page.sessions as s (s.id)}
          <li>
            <div class="what">
              <span class="name">{s.current ? 'This device' : 'Another device'} · {s.passkey_label || 'passkey'}</span>
              <!-- the id is what `sudo flynnosd owner approval-device <id>` binds -->
              <span class="hint">Since {at(s.created)} · last seen {at(s.last_seen)} · {s.source} · id {s.id}</span>
            </div>
            {#if !s.current}
              <button
                class="btn"
                type="button"
                aria-label={`End the session from ${s.source}, since ${at(s.created)}`}
                disabled={busy}
                onclick={() => void step('Session ended.', () => revokeSession(s.id))}
              >
                End
              </button>
            {/if}
          </li>
        {:else}
          <li class="hint">No sessions.</li>
        {/each}
      </ul>
    </section>

    <section aria-labelledby="h-tokens">
      <h2 id="h-tokens">Agent tokens</h2>
      <ul class="rows">
        {#each page.tokens as t (t.id)}
          <li>
            <div class="what">
              <span class="name">{t.label || t.client_id} · {t.agent}</span>
              <span class="hint">
                {t.scopes.join(', ') || 'no scopes'} · approved by {t.approved_by} · last used {at(t.last_used)}
              </span>
            </div>
            {#if is('token', t.id)}
              <button class="btn btn-danger" type="button" disabled={busy} onclick={runPending}>
                Revoke with a passkey check
              </button>
              <button class="btn btn-quiet" type="button" disabled={busy} onclick={() => (pending = null)}>Cancel</button>
            {:else}
              <button
                class="btn"
                type="button"
                aria-label={`Revoke token ${t.label || t.client_id}`}
                disabled={busy}
                onclick={() => ask({ kind: 'token', id: t.id })}
              >
                Revoke
              </button>
            {/if}
          </li>
        {:else}
          <li class="hint">No agent tokens.</li>
        {/each}
      </ul>
    </section>

    <section aria-labelledby="h-extension">
      <h2 id="h-extension">Chrome extension</h2>
      <ul class="rows">
        {#each page.extensions ?? [] as x (x.id)}
          <li>
            <div class="what">
              <span class="name">Extension {x.client_id.slice(0, 8)}</span>
              <span class="hint">{x.scopes.join(', ')} · connected {at(x.created)} · ends {at(x.expires)}</span>
            </div>
            <button
              class="btn"
              type="button"
              aria-label={`End extension token connected ${at(x.created)}`}
              disabled={busy}
              onclick={() => void step('Extension token ended.', () => revokeExtToken(x.id))}
            >
              End
            </button>
          </li>
        {:else}
          <li class="hint">Not connected.</li>
        {/each}
      </ul>
      {#if (page.extensions ?? []).length > 1}
        <div class="toolbar">
          <button
            class="btn"
            type="button"
            disabled={busy}
            onclick={() => void step('Every extension token ended.', async () => void (await revokeAllExtTokens()))}
          >
            End all
          </button>
        </div>
      {/if}
    </section>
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
  }

  .msg {
    min-height: 1.4em;
    color: var(--up);
    font-size: var(--fs-s);
  }

  .problem {
    color: var(--needs);
    font-size: var(--fs-s);
  }

  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .confirm {
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
    padding: var(--sp-4);
    background: var(--ink-2);
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  input {
    min-height: 48px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink);
    color: var(--text);
    font-size: max(16px, 1rem);
  }

  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
    overflow: hidden;
  }

  .rows li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    padding: var(--sp-3) var(--sp-4);
  }

  .rows li + li {
    border-top: 1px solid var(--line);
  }

  .what {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
    flex: 1 1 200px;
  }

  .name {
    overflow-wrap: anywhere;
  }
</style>
