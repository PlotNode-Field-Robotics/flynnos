<script lang="ts">
  // 'Forget N files' (FT-1939): the sheet names every chosen file and takes a
  // tick and one fresh passkey check, which the server binds to exactly that
  // set. A file that came into use meanwhile is left, and named afterwards.
  import { ApiFailure, Unconfirmed } from './api';
  import { asOwner } from './auth';
  import { forgetRefusal, type ForgetSetReply, type LooseFile } from './forget';
  import { sizeText } from './item';
  import Sheet from './Sheet.svelte';
  import { status } from './status.svelte';

  let {
    onchanged,
    onfinished,
  }: {
    /** Read the list and the page behind again. */
    onchanged: () => void;
    /** The set is done with: drop the ticks. */
    onfinished: () => void;
  } = $props();

  /** The set as it was when the sheet opened; null: closed. */
  let files = $state.raw<LooseFile[] | null>(null);
  let note = $state('');
  let done = $state(false);
  let reply = $state.raw<ForgetSetReply | null>(null);
  let understood = $state(false);
  let busy = $state(false);
  const offline = $derived(status.reach === 'down');
  const count = (n: number) => `${n} ${n === 1 ? 'file' : 'files'}`;
  const nameOf = (f: LooseFile) => (f.name_hidden ? 'Name not shown' : f.names.join(', ') || 'No name');
  const nameFor = (blob: string) => {
    const f = files?.find((x) => x.blob === blob);
    return f ? `${nameOf(f)} (${sizeText(f.size)})` : blob;
  };

  export function open(of: LooseFile[]) {
    if (busy) return;
    files = [...of];
    note = '';
    done = false;
    reply = null;
    understood = false;
  }

  function close() {
    if (busy) return;
    files = null;
  }

  async function go() {
    if (!files || busy || offline || !understood) return;
    busy = true;
    note = '';
    try {
      const r = await asOwner<ForgetSetReply>({ op: 'forget_files', blobs: files.map((f) => f.blob) }, 'Flynn forgot files in the Portal');
      reply = r;
      done = true;
      const n = r.forgotten.length;
      note = !n ? 'Nothing was forgotten.' : r.purge_incomplete ? `${count(n)} forgotten, but FlynnOS has not finished deleting. It tries again by itself.` : `${count(n)} forgotten. The same files cannot be uploaded again.`;
      onfinished();
      onchanged();
    } catch (e) {
      if (e instanceof Unconfirmed) {
        done = true;
        note = 'No clear reply came back, so it is not known whether the files were forgotten. Reload before you try again.';
        onfinished();
        onchanged();
      } else {
        note = forgetRefusal(e);
        if (e instanceof ApiFailure && (e.status === 409 || e.status === 422)) onchanged();
      }
    }
    busy = false;
  }
</script>

<Sheet open={files !== null} title="Forget files" onclose={close}>
  {#if files}
    <div class="forget" data-testid="forget-set-sheet">
      {#if note}<p role={done ? 'status' : 'alert'} data-testid="forget-set-note">{note}</p>{/if}
      {#if done}
        {#if reply?.left.length}
          <h3>Not forgotten ({reply.left.length})</h3>
          <ul data-testid="forget-set-left">
            {#each reply.left as l (l.blob)}<li><strong>{nameFor(l.blob)}</strong>: {l.why}</li>{/each}
          </ul>
        {/if}
      {:else}
        <p><strong>{count(files.length)}</strong></p>
        <!-- it scrolls, so a keyboard must be able to reach it -->
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <ul class="names" data-testid="forget-set-names" tabindex="0" aria-label="The files to forget">
          {#each files as f (f.blob)}
            <li>
              {nameOf(f)} <span class="hint">{f.mime}, {sizeText(f.size)}</span>
              {#each f.older ?? [] as id (id)}<span class="older">An older version of {id} uses this.</span>{/each}
            </li>
          {/each}
        </ul>
        <p data-testid="forget-set-warning">
          This cannot be undone. The files are removed from FlynnOS now. Their names, notes and fingerprints stay in the history, and so does any text pulled out of them. Older backups still hold them: ARCADE keeps the last 14, and copies on
          your Mac. Restoring one brings them back. Copies already downloaded stay.
        </p>
        <label class="tick"><input type="checkbox" bind:checked={understood} disabled={busy} /> I understand this cannot be undone</label>
        <!-- Enter never forgets a file -->
        <button
          type="button"
          class="btn btn-danger"
          data-testid="forget-set-passkey"
          disabled={!understood || busy || offline}
          onkeydown={(e) => e.key === 'Enter' && e.preventDefault()}
          onclick={() => void go()}>{busy ? 'Waiting for the passkey…' : `Forget ${count(files.length)} with Face ID / Touch ID`}</button
        >
        {#if offline}<p class="hint">Forgetting needs a connection.</p>{/if}
      {/if}
    </div>
  {/if}
</Sheet>

<style>
  .forget {
    overflow-wrap: anywhere;
  }

  .names {
    max-height: 35dvh;
    overflow: auto;
    border: 1px solid var(--line);
    padding: var(--sp-2) var(--sp-2) var(--sp-2) var(--sp-5);
  }

  .older {
    display: block;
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
