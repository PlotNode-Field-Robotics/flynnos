<script lang="ts">
  // Pin / Unpin on a Codex article (FT-1557). Only the owner pins (CLU
  // CDX-002), so it takes a fresh passkey check through the owner step-up
  // (lib/auth.ts asOwner), bound to this article at the version shown. The
  // sheet says what is being pinned before the check is asked for.
  import { ApiFailure, Unconfirmed } from './api';
  import { PlanDiffers, asOwner, sayError } from './auth';
  import { getItem, type ArticleView } from './item';
  import Sheet from './Sheet.svelte';
  import { status } from './status.svelte';

  let {
    article,
    id,
    title,
    version,
    onchanged,
  }: {
    article: ArticleView;
    id: string;
    title: string;
    /** The item version on screen (`v:N`): the only one the pin is for. */
    version: string;
    /** Read the item again. */
    onchanged?: () => void;
  } = $props();

  const when = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });
  const CHANGED = 'This article changed since you opened it. It is reloaded; look again, then try again.';
  const UNREAD = 'The article could not be read again to check it. Try again.';
  class Unread extends Error {}

  /** What the sheet showed, held so a reload behind it cannot swap it. */
  let ask = $state<{ id: string; v: string; pin: boolean; title: string; by: string; t: number | null; text: string } | null>(null);
  let busy = $state(false);
  let note = $state<{ id: string; text: string; failed: boolean } | null>(null);
  const offline = $derived(status.reach === 'down');

  /** What makes the text: the version, and for Flynn's own words the stored parts too. */
  const textOf = (v: string, a: ArticleView) =>
    JSON.stringify([v, a.type === 'words' ? a.files.map((f) => [f.name, f.versions, f.at]) : []]);

  /** Who last changed the text, and when: pins, stars and read marks are not text. */
  function lastText(a: ArticleView): { by: string; t: number | null } {
    const marks = ['pinned', 'favorite', 'reviewed', 'tags', 'cover'];
    const v = a.versions.find((x) => x.what === 'created' || x.fields.some((f) => !marks.includes(f)));
    let last = { by: v?.by ?? 'unknown', t: v?.t ?? null };
    if (a.type === 'words') for (const f of a.files) if (f.at > (last.t ?? 0)) last = { by: f.by, t: f.at };
    return last;
  }

  function open() {
    note = null;
    ask = { id, v: version, pin: !article.pinned, title, ...lastText(article), text: textOf(version, article) };
  }

  /** Null: it could not be read again, so nothing is known. */
  async function changed(a: { id: string; text: string }): Promise<boolean | null> {
    try {
      const now = await getItem(a.id);
      return !now.article || textOf(now.v, now.article) !== a.text;
    } catch {
      return null;
    }
  }

  async function go() {
    const a = ask;
    if (!a || busy) return;
    busy = true;
    const nothing = a.pin ? 'Nothing was pinned.' : 'Nothing was unpinned.';
    let said: { id: string; text: string; failed: boolean };
    try {
      await asOwner(
        { op: 'update', id: a.id, expected_version: a.v, set: { pinned: a.pin } },
        `Flynn ${a.pin ? 'pinned' : 'unpinned'} an article in the Portal`,
        [a.id],
        async () => {
          // the version is the server's to check; parts of Flynn's words do not move it
          const now = await changed(a);
          if (now === null) throw new Unread();
          if (now) throw new PlanDiffers();
        },
      );
      said = { id: a.id, text: a.pin ? 'Pinned. Every agent reads it first.' : 'Unpinned.', failed: false };
    } catch (e) {
      said = { id: a.id, text: `${await why(e, a)} ${e instanceof Unconfirmed ? '' : nothing}`.trim(), failed: true };
    }
    note = said;
    ask = null;
    busy = false;
    onchanged?.();
  }

  async function why(e: unknown, a: { id: string; text: string }): Promise<string> {
    if (e instanceof Unread) return UNREAD;
    if (e instanceof Unconfirmed) return 'No clear reply came back, so it is not known if it was saved. Reload before you try again.';
    if (e instanceof PlanDiffers || (e instanceof ApiFailure && (e.status === 409 || e.code === 'conflict'))) return CHANGED;
    if (e instanceof ApiFailure) {
      if (e.code === 'sign_in_required') return 'You are signed out.';
      if (e.code === 'reauth_required') return 'This Portal session was not opened with a passkey. Sign out, sign in with Face ID / Touch ID, then try again.';
    }
    // a part added during the check fails it: say what happened
    if (await changed(a)) return CHANGED;
    if (e instanceof ApiFailure && e.status !== 401 && e.status !== 429) return `The server said no (${e.status}).`;
    return sayError(e);
  }
</script>

<button type="button" class="btn btn-quiet" data-testid="pin-open" disabled={offline || busy} onclick={open}>{article.pinned ? 'Unpin' : 'Pin'}</button>
{#if offline}<span class="hint" data-testid="pin-offline">Pinning needs a connection.</span>{/if}
{#if note && note.id === id}
  <span class="hint" role={note.failed ? 'alert' : 'status'} data-testid="pin-note">{note.text}</span>
{/if}
<Sheet open={ask !== null} title={ask?.pin === false ? 'Unpin this article' : 'Pin this article'} onclose={() => !busy && (ask = null)}>
  {#if ask}
    <div data-testid="pin-confirm">
      <p><strong>{ask.title}</strong> <span class="mono">{ask.id}</span></p>
      <p>Version {ask.v.replace('v:', '')}. Text last changed by {ask.by}{ask.t === null ? '' : `, ${when.format(new Date(ask.t))}`}.</p>
      <p class="hint">{ask.pin ? 'Every agent reads a pinned article as your standing instructions.' : 'Agents will no longer be given it first.'}</p>
      <button type="button" class="btn btn-primary" data-testid="pin-passkey" disabled={busy || offline} onclick={() => void go()}
        >{busy ? 'Waiting for the passkey…' : `${ask.pin ? 'Pin' : 'Unpin'} with Face ID / Touch ID`}</button
      >
    </div>
  {/if}
</Sheet>
