<script lang="ts">
  // The article's main picture (FT-2008): pick one of its pictures, add a new
  // one from this device and use it at once, or go back to automatic (the
  // first picture attached). A signed-in session is enough, as for any edit:
  // no passkey check.
  import Picture from './Picture.svelte';
  import Sheet from './Sheet.svelte';
  import { applyOnce, explain } from './bulk';
  import { isPicture, type Pic } from './codex';
  import type { ArticleFile } from './item';
  import { photoName } from './photo';
  import { isConflict } from './ticketEdit';
  import { pick, send, uploadText } from './upload';

  let {
    open = $bindable(false),
    id,
    version,
    files,
    pics,
    cover,
    onchanged,
  }: {
    open?: boolean;
    id: string;
    /** The item version on screen (`v:N`): the change is pinned to it. */
    version: string;
    files: readonly ArticleFile[];
    /** The article's pictures; the first is the one shown now. */
    pics: readonly Pic[];
    cover: string | null;
    /** Read the article again. */
    onchanged?: () => void;
  } = $props();

  /** What is being done, in words; empty when nothing is. */
  let busy = $state('');
  let failed = $state('');
  let input: HTMLInputElement | undefined = $state();

  function close() {
    if (busy) return;
    failed = '';
    open = false;
  }

  /** The article a change is for. Taken before any wait: the props follow the page. */
  interface Target {
    id: string;
    version: string;
  }

  async function write(ops: Record<string, unknown>[], reason: string) {
    busy = 'Saving…';
    try {
      await applyOnce(ops, reason);
      open = false;
    } catch (e) {
      failed = isConflict(e) ? 'The page changed meanwhile, so nothing was saved. It is reloaded: try again.' : explain(e);
    }
    busy = '';
    onchanged?.();
  }

  const set = (change: Record<string, unknown>, to: Target = { id, version }) => ({ op: 'update', id: to.id, expected_version: to.version, ...change });

  function choose(name: string) {
    failed = '';
    void write([set({ set: { cover: name } })], 'Flynn chose the cover picture in the Portal');
  }

  function automatic() {
    failed = '';
    void write([set({ unset: ['cover'] })], 'Flynn removed the chosen cover in the Portal');
  }

  /** A name no file of the article has: the same name again would replace that file. */
  function freeName(file: File): string {
    const taken = new Set(files.map((f) => f.name.trim().toLowerCase()));
    // a phone calls every camera picture image.jpg
    let name = /^image\.\w+$/i.test(file.name) ? photoName(file.type, new Date(file.lastModified || Date.now())) : file.name;
    const dot = name.lastIndexOf('.');
    const [stem, ext] = dot > 0 ? [name.slice(0, dot), name.slice(dot)] : [name, ''];
    for (let n = 2; taken.has(name.trim().toLowerCase()); n += 1) name = `${stem}-${n}${ext}`;
    return name;
  }

  async function add(file: File) {
    failed = '';
    // the page may go to another article while the bytes are sent: the
    // picture stays with the one it was chosen for
    const to: Target = { id, version };
    // `accept` is only a hint to the file chooser
    if (!isPicture({ mime: file.type })) {
      failed = 'Not added: it is not a JPEG, PNG, GIF or WebP picture.';
      return;
    }
    const picked = pick(new File([file], freeName(file), { type: file.type }));
    if (picked.error) {
      failed = `Not added: ${picked.error}`;
      return;
    }
    busy = 'Sending the picture…';
    let stored;
    try {
      stored = await send(picked, 'picture');
    } catch (e) {
      failed = `Not added: ${uploadText(e)}`;
      busy = '';
      return;
    }
    await write(
      [{ op: 'attach', id: to.id, blob: stored.blob, filename: stored.filename }, set({ set: { cover: stored.filename } }, to)],
      'Flynn added a cover picture in the Portal',
    );
  }
</script>

<Sheet {open} title="Article picture" onclose={close}>
  {#if open}
    <div class="cover" data-testid="cover-sheet">
      <p class="hint">No Face ID or Touch ID needed.</p>
      {#if pics.length}
        <p class="hint">Press a picture to make it the main one.</p>
        <div class="grid">
          {#each pics as p, i (p.name)}
            <button type="button" class:now={i === 0} aria-pressed={i === 0} aria-label={`Use ${p.caption || p.name}`} disabled={busy !== ''} onclick={() => choose(p.name)}>
              <Picture hex={p.hex} alt={p.caption || p.name} width={400} fit="cover" />
              {#if i === 0}<span>Now</span>{/if}
            </button>
          {/each}
        </div>
      {/if}
      <!-- these four types only, so an iPhone hands over a JPEG, not a HEIC -->
      <input
        bind:this={input}
        class="file"
        type="file"
        accept="image/jpeg,image/png,image/gif,image/webp"
        tabindex="-1"
        aria-hidden="true"
        data-testid="cover-input"
        onchange={(e) => {
          const el = e.currentTarget as HTMLInputElement;
          const file = el.files?.[0];
          el.value = '';
          if (file) void add(file);
        }}
      />
      <button type="button" class="btn btn-primary" data-testid="cover-add" disabled={busy !== ''} onclick={() => input?.click()}>Add a new picture</button>
      {#if cover}
        <button type="button" class="btn btn-quiet" data-testid="cover-auto" disabled={busy !== ''} onclick={automatic}>Back to automatic (first picture)</button>
      {/if}
      {#if busy}<p role="status">{busy}</p>{/if}
      {#if failed}<p class="warn" role="alert" data-testid="cover-msg">{failed}</p>{/if}
    </div>
  {/if}
</Sheet>

<style>
  .cover {
    display: grid;
    gap: var(--sp-3);
  }

  .cover p {
    margin: 0;
  }

  .grid {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: var(--sp-2);
  }

  .grid button {
    position: relative;
    aspect-ratio: 1;
    padding: 0;
    overflow: hidden;
    border: 2px solid var(--line);
    border-radius: 6px;
    background: #fff;
    cursor: pointer;
  }

  .grid button.now {
    border-color: var(--live);
  }

  .grid span {
    position: absolute;
    left: 4px;
    bottom: 4px;
    padding: 0 6px;
    border-radius: 4px;
    background: var(--ink-2);
    color: var(--text);
    font-size: var(--fs-xs);
  }

  .file {
    position: absolute;
    width: 1px;
    height: 1px;
    opacity: 0;
    pointer-events: none;
  }

  .warn {
    color: var(--needs);
  }
</style>
