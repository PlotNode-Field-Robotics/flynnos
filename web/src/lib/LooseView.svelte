<script lang="ts">
  // One stored file opened in the page (FT-2010); see lib/looseKind.ts. A file on
  // no page is read from the owner's address; an attached one (words only: an
  // article draws its own pictures and PDF pages) from the file's address.
  import { blobHref } from './item';
  import Markdown from './Markdown.svelte';
  import type { ViewKind } from './looseKind';
  import { looseHref, loosePage, fileText } from './looseView';
  import { status } from './status.svelte';

  let { hex, name, kind, attached = false }: { hex: string; name: string; kind: ViewKind; attached?: boolean } = $props();

  let open = $state(false);
  let words = $state<string | null>(null);
  let pages = $state(0);
  let page = $state(1);
  let drawing = $state.raw<ImageBitmap | null>(null);
  let canvas = $state<HTMLCanvasElement>();
  /** Only the newest ask is shown: an answer for a page already turned is dropped. */
  let ask = 0;
  let failed = $state(false);
  // the offline copy keeps no file bytes, so Open could only fail there
  const offline = $derived(status.auth === 'unreachable');

  async function load() {
    const mine = ++ask;
    failed = false;
    drawing = null;
    try {
      if (kind === 'pdf') {
        const got = await loosePage(hex, page);
        if (mine !== ask) return;
        pages = got.pages;
        drawing = got.picture;
      } else if (kind !== 'picture') words = await fileText(attached ? blobHref(hex) : looseHref(hex));
    } catch {
      if (mine === ask) failed = true;
    }
  }

  function turn(by: number) {
    page += by;
    void load();
  }

  $effect(() => {
    if (!canvas || !drawing) return;
    canvas.width = drawing.width;
    canvas.height = drawing.height;
    canvas.getContext('2d')?.drawImage(drawing, 0, 0);
  });

  function toggle() {
    open = !open;
    if (open) void load();
  }
</script>

<button type="button" class="btn btn-quiet" aria-expanded={open} aria-label={`${open ? 'Close' : 'Open'} ${name}`} disabled={offline} onclick={toggle}>{open ? 'Close' : 'Open'}</button>
{#if offline}<span class="hint">Opening it needs the server.</span>{/if}
{#if open && !offline}
  <div class="view" data-testid="loose-view">
    {#if failed}
      <p role="alert">It cannot be shown here. Download it instead.</p>
      <button type="button" class="btn btn-quiet" onclick={() => void load()}>Try again</button>
    {:else if kind === 'picture'}
      <img src={looseHref(hex)} alt={name} onerror={() => (failed = true)} />
    {:else if kind === 'pdf'}
      {#if pages === 0}
        <p class="hint" role="status">Loading the file.</p>
      {:else}
        <p class="turn">
          <button type="button" class="btn btn-quiet" disabled={page <= 1} onclick={() => turn(-1)}>Previous page</button>
          <span>Page {page} of {pages}</span>
          <button type="button" class="btn btn-quiet" disabled={page >= pages} onclick={() => turn(1)}>Next page</button>
        </p>
        {#if drawing}
          <div role="img" aria-label={`Page ${page} of ${name}`}><canvas bind:this={canvas}></canvas></div>
        {:else}
          <p class="hint" role="status">Loading the page.</p>
        {/if}
      {/if}
    {:else if words === null}
      <p class="hint" role="status">Loading the file.</p>
    {:else if kind === 'markdown'}
      <Markdown source={words} ids />
    {:else}
      <pre>{words}</pre>
    {/if}
  </div>
{/if}

<style>
  .view {
    max-height: 70dvh;
    overflow: auto;
    overflow-wrap: anywhere;
    border: 1px solid var(--line);
    border-radius: 10px;
    padding: var(--sp-3);
  }

  img,
  canvas {
    display: block;
    max-width: 100%;
    height: auto;
  }

  pre {
    margin: 0;
    white-space: pre-wrap;
    font: var(--fs-xs) var(--font-mono);
  }

  .turn {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
    align-items: center;
  }
</style>
