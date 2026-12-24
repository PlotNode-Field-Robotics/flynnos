<script lang="ts">
  // 'Forget this file' (FT-1554): the sheet says what the file is and every
  // place it is used, then takes a tick and a fresh passkey check. The server
  // checks the uses shown here again; if they changed, nothing is deleted.
  import { ApiFailure, Unconfirmed } from './api';
  import { asOwner, sayError } from './auth';
  import { readFile, type FileReport } from './forget';
  import { forgottenText, sizeText } from './item';
  import { itemHref } from './router.svelte';
  import Sheet from './Sheet.svelte';
  import { status } from './status.svelte';

  let { onchanged }: { /** Read the page behind again. */ onchanged: () => void } = $props();

  const CHANGED = 'Where this file is used changed meanwhile. Nothing was deleted. This is how it is now.';

  let hex = $state<string | null>(null);
  let file = $state<FileReport | null>(null);
  /** What happened; with `done`, the whole answer. */
  let note = $state('');
  let done = $state(false);
  let failed = $state(false);
  let understood = $state(false);
  let busy = $state(false);
  let asked = 0;
  const day = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium' });
  const offline = $derived(status.reach === 'down');

  export function open(of: string) {
    if (busy) return;
    hex = of;
    file = null;
    note = '';
    done = false;
    void read();
  }

  async function read() {
    const of = hex;
    if (!of) return;
    const n = ++asked;
    failed = false;
    understood = false;
    try {
      const r = await readFile(of);
      if (n === asked) file = r;
    } catch (e) {
      if (n !== asked) return;
      file = null;
      failed = true;
      note = e instanceof ApiFailure && e.status === 404 ? 'FlynnOS has no such stored file.' : e instanceof ApiFailure && e.code === 'sign_in_required' ? 'You are signed out.' : 'Could not read where this file is used. Nothing changed.';
    }
  }

  function close() {
    if (busy) return;
    asked += 1;
    hex = null;
  }

  async function go() {
    const f = file;
    if (!f || busy || offline || !understood) return;
    busy = true;
    note = '';
    try {
      const r = await asOwner<{ purge_incomplete?: boolean }>({ op: 'forget_file', blob: f.blob, uses: f.uses }, 'Flynn forgot a file in the Portal');
      done = true;
      note = r.purge_incomplete ? 'Forgotten, but FlynnOS has not finished deleting it. It tries again by itself.' : 'Forgotten. The same file cannot be uploaded again.';
      onchanged();
    } catch (e) {
      if (e instanceof Unconfirmed) {
        done = true;
        note = 'No clear reply came back, so it is not known whether the file was forgotten. Reload before you try again.';
        onchanged();
      } else if (e instanceof ApiFailure && e.code === 'conflict') {
        note = CHANGED;
        onchanged();
        await read();
      } else {
        note = why(e);
        // the server's answer may be about something new: show what is so now
        if (e instanceof ApiFailure && (e.status === 409 || e.status === 422)) await read();
      }
    }
    busy = false;
  }

  function why(e: unknown): string {
    if (e instanceof ApiFailure) {
      if (e.code === 'sign_in_required') return 'You are signed out. Nothing was forgotten.';
      if (e.code === 'reauth_required') return 'This Portal session was not opened with a passkey. Sign out, sign in with Face ID / Touch ID, then try again.';
      if (e.status !== 401 && e.status !== 429) {
        const reason = e.problems.join(' ') || e.detail || `error ${e.status}`;
        return `FlynnOS refused: ${reason}. Nothing was forgotten.`;
      }
    }
    return sayError(e);
  }
</script>

<Sheet open={hex !== null} title="Forget this file" onclose={close}>
  {#if hex !== null}
    <div class="forget" data-testid="forget-sheet">
      {#if note}<p role={done ? 'status' : 'alert'} data-testid="forget-note">{note}</p>{/if}
      {#if done}
        <!-- nothing more to do here -->
      {:else if failed}
        <button type="button" class="btn" onclick={() => ((note = ''), void read())}>Try again</button>
      {:else if !file}
        <p class="hint" role="status">Reading where it is used…</p>
      {:else}
        {#if file.names.length || !file.name_note}<p><strong>{file.names.length ? file.names.join(', ') : 'This file has no name'}</strong></p>{/if}
        {#if file.name_note}<p data-testid="forget-name-note">{file.name_note}</p>{/if}
        <p class="hint">{file.mime}, {sizeText(file.size)}</p>
        <p class="hint">Uploaded {day.format(new Date(file.uploaded.at))} by {file.uploaded.by}</p>
        {#if file.places.length || file.hidden}
          <h3>Where it is used</h3>
          <ul data-testid="forget-places">
            {#each file.places as p, i (i)}
              <li>
                <a href={itemHref(p.item)} onclick={close}>{p.item}</a>
                {p.kind}, {p.comment ? 'mentioned in a comment' : p.link ? 'attached' : `in ${p.field ?? 'a field'}`}{p.live ? '' : ' (removed)'}
              </li>
            {/each}
            {#if file.hidden}<li>{file.hidden} hidden {file.hidden === 1 ? 'use' : 'uses'}, not named here</li>{/if}
          </ul>
        {:else}
          <p>It is not used anywhere.</p>
        {/if}
        {#each file.older ?? [] as id (id)}<p>An older version of <a href={itemHref(id)} onclick={close}>{id}</a> uses this.</p>{/each}
        {#if file.forgotten}
          <p data-testid="forget-already">{forgottenText(file.forgotten.at)}.</p>
        {:else if file.blockers.length}
          <div role="alert" data-testid="forget-blocked">
            <p>It cannot be forgotten now:</p>
            <ul>{#each file.blockers as b, i (i)}<li>{b}</li>{/each}</ul>
          </div>
        {/if}
        <p data-testid="forget-warning">
          This cannot be undone. The file is removed from FlynnOS now. Its name, notes and fingerprint stay in the history{file.text_stays_in_history ? ', and so does text pulled out of it' : ''}. Older backups still hold it: ARCADE keeps the last
          14, and copies on your Mac. Restoring one brings it back. Copies already downloaded stay.
        </p>
        {#if !file.forgotten && !file.blockers.length}
          <label class="tick"><input type="checkbox" bind:checked={understood} disabled={busy} /> I understand this cannot be undone</label>
          <!-- Enter never forgets a file -->
          <button
            type="button"
            class="btn btn-danger"
            data-testid="forget-passkey"
            disabled={!understood || busy || offline}
            onkeydown={(e) => e.key === 'Enter' && e.preventDefault()}
            onclick={() => void go()}>{busy ? 'Waiting for the passkey…' : 'Forget it with Face ID / Touch ID'}</button
          >
          {#if offline}<p class="hint">Forgetting needs a connection.</p>{/if}
        {/if}
      {/if}
    </div>
  {/if}
</Sheet>

<style>
  .forget {
    overflow-wrap: anywhere;
  }

  .tick {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 44px;
    margin-bottom: var(--sp-2);
  }

  li {
    margin-bottom: var(--sp-2);
  }
</style>
