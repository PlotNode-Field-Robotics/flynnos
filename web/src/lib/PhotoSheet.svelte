<script lang="ts">
  // Codex C8 (FT-1035): add a photo to an article from the phone. The
  // camera (or the photo library) gives a file; this sheet asks for a
  // caption and the section it belongs in, then stores it: the bytes go to
  // POST /api/v1/upload, and one plan attaches the file (with its caption)
  // and, when a section was picked, adds a figure line at the end of that
  // section, pinned to the version on screen. If the article changed
  // meanwhile nothing is attached and the sheet says so; the photo stays
  // picked, so Save again works after the page reloads.
  import Sheet from './Sheet.svelte';
  import { Unconfirmed } from './api';
  import { applyOnce, PlanGone } from './bulk';
  import { failText, isConflict } from './ticketEdit';
  import { sizeText } from './item';
  import { pick, send, uploadText, type Picked } from './upload';
  import { bodySections, captionLine, photoName, withFigure } from './photo';

  let {
    id,
    version,
    body,
    file = $bindable(null),
    onadded,
  }: {
    id: string;
    /** The item version on screen (`v:N`): the plan is pinned to it. */
    version: string;
    body: string;
    /** The photo picked; null closes the sheet. */
    file?: File | null;
    onadded?: () => void;
  } = $props();

  let caption = $state('');
  let section = $state('-1');
  let picked = $state<Picked | null>(null);
  let phase = $state<'idle' | 'saving' | 'stale' | 'failed' | 'unknown'>('idle');
  let why = $state('');
  // What was sent with no clear answer. Save sends exactly this again, even
  // when the page has a newer version by now: ops built anew would be a second
  // attach and a second figure (FT-1524).
  let held = $state.raw<Record<string, unknown>[] | null>(null);

  const sections = $derived(bodySections(body));

  // a new photo starts a new sheet, with its own dated name
  $effect(() => {
    const f = file;
    if (!f) return;
    const named = new File([f], photoName(f.type, new Date(f.lastModified || Date.now())), { type: f.type });
    // a plain local: reading the state back here would rerun this on every change to it
    const p = pick(named);
    picked = p;
    held = null;
    caption = '';
    section = '-1';
    phase = p.error ? 'failed' : 'idle';
    why = p.error;
  });

  function close() {
    if (phase === 'saving') return;
    held = null;
    file = null;
  }

  async function save() {
    const p = picked;
    if (!p || p.hopeless || phase === 'saving') return;
    phase = 'saving';
    why = '';
    try {
      p.stored ??= await send(p);
    } catch (e) {
      phase = 'failed';
      why = uploadText(e);
      return;
    }
    let ops = held;
    if (!ops) {
      const cap = captionLine(caption);
      ops = [{ op: 'attach', id, blob: p.stored.blob, filename: p.stored.filename, ...(cap ? { caption: cap } : {}) }];
      const at = Number(section);
      if (at >= 0) ops.push({ op: 'update', id, expected_version: version, set: { body: withFigure(body, at, p.stored.filename, cap) } });
    }
    const reason = 'added a photo from the phone';
    try {
      await applyOnce(ops, reason);
    } catch (e) {
      // a plan the server has lost cannot be sent again
      held = e instanceof Unconfirmed && !(e instanceof PlanGone) ? ops : null;
      if (isConflict(e)) {
        phase = 'stale';
        onadded?.();
        return;
      }
      phase = e instanceof Unconfirmed ? 'unknown' : 'failed';
      why = failText(e);
      return;
    }
    held = null;
    phase = 'idle';
    file = null;
    onadded?.();
  }
</script>

<Sheet open={file !== null} title="Add a photo" onclose={close}>
  {#if picked}
    <form
      class="photo"
      data-testid="photo-sheet"
      onsubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <p class="hint mono" data-testid="photo-name">{picked.file.name} · {sizeText(picked.file.size)}</p>
      <label>
        <span>Caption</span>
        <input type="text" bind:value={caption} disabled={held !== null} maxlength="200" placeholder="What it shows" data-testid="photo-caption" />
      </label>
      <label>
        <span>Where it goes</span>
        <select bind:value={section} disabled={held !== null} data-testid="photo-section">
          <option value="-1">Files only (not in the text)</option>
          {#each sections as s (s.line)}
            <option value={String(s.line)}>End of “{s.label}”</option>
          {/each}
        </select>
      </label>
      {#if phase === 'stale'}
        <p class="msg warn" role="status" data-testid="photo-msg">The page changed while you added it, so the photo is not on it yet. It is reloaded: pick the place again and press Save.</p>
      {:else if phase === 'failed' && why}
        <p class="msg warn" role="status" data-testid="photo-msg">Not added: {why}</p>
      {:else if phase === 'unknown'}
        <p class="msg warn" role="status" data-testid="photo-msg">{why}</p>
      {/if}
      <div class="do">
        <button class="btn btn-quiet" type="button" onclick={close} disabled={phase === 'saving'}>Cancel</button>
        <button class="btn btn-primary" type="submit" disabled={phase === 'saving' || picked.hopeless} data-testid="photo-save"
          >{phase === 'saving' ? (picked.stored ? 'Saving…' : `Sending ${picked.percent}%`) : 'Save'}</button
        >
      </div>
    </form>
  {/if}
</Sheet>

<style>
  .photo {
    display: grid;
    gap: var(--sp-3);
    padding: var(--sp-2) var(--sp-4) var(--sp-4);
  }

  label {
    display: grid;
    gap: var(--sp-1);
  }

  label span {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  input,
  select {
    width: 100%;
    min-height: 44px;
  }

  .msg {
    margin: 0;
    font-size: var(--fs-s);
  }

  .msg.warn {
    color: var(--needs);
  }

  .do {
    display: flex;
    justify-content: flex-end;
    gap: var(--sp-2);
  }
</style>
