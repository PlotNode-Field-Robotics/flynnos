<script lang="ts">
  // The Codex PDF viewer (C7, FT-1034): one page of an attached PDF at a time,
  // drawn by the server's jailed preview worker as a picture
  // (/api/v1/blob/<hex>?page=N&w=1200). Arrow keys, the side buttons or a
  // swipe turn the page; Escape, the close button or a click outside closes
  // it. The page count comes from the server's X-Page-Count; until it is
  // known the next button stays, and a page past the end says so. Nothing is
  // run from the PDF in the browser: it only ever sees PNG pictures.
  import { originalHref } from './codex';
  import { sizeText, type ArticleFile } from './item';
  import { pageHref } from './pdfs';

  let {
    file = $bindable(null),
    page = $bindable(1),
    why = '',
  }: {
    /** The PDF shown; null closes the viewer. */
    file?: ArticleFile | null;
    page?: number;
    /** What opened it (a claim's words), shown above the page. */
    why?: string;
  } = $props();

  let dialog: HTMLDialogElement | undefined = $state();
  const hex = $derived(file ? (/([0-9a-f]{64})$/.exec(file.blob)?.[1] ?? null) : null);
  let pages = $state<number | null>(null);
  let broken = $state(false);
  let loaded = $state(false);

  $effect(() => {
    if (!dialog) return;
    if (file && !dialog.open) dialog.showModal();
    else if (!file && dialog.open) dialog.close();
  });

  // the page count, once per file: the small first page, which the file card
  // has usually asked for already (the server's cache keeps it)
  $effect(() => {
    const h = hex;
    pages = null;
    if (!h) return;
    const ctl = new AbortController();
    fetch(pageHref(h, 1, 400), { credentials: 'same-origin', signal: ctl.signal })
      .then((r) => {
        const n = Number(r.headers.get('x-page-count'));
        if (r.ok && Number.isInteger(n) && n >= 1) pages = n;
      })
      .catch(() => {
        // no count: the buttons stay and a page past the end says so
      });
    return () => ctl.abort();
  });

  // a new page starts loading afresh
  $effect(() => {
    void page;
    void hex;
    broken = false;
    loaded = false;
  });

  const canBack = $derived(page > 1);
  const canOn = $derived(pages === null ? !broken : page < pages);

  function turn(d: number) {
    const n = page + d;
    if (n < 1 || (pages !== null && n > pages)) return;
    page = n;
  }

  function onkeydown(e: KeyboardEvent) {
    if (e.key === 'ArrowRight' || e.key === 'PageDown') {
      e.preventDefault();
      turn(1);
    } else if (e.key === 'ArrowLeft' || e.key === 'PageUp') {
      e.preventDefault();
      turn(-1);
    }
  }

  let startX: number | null = null;
  let startY = 0;
  function down(e: PointerEvent) {
    startX = e.clientX;
    startY = e.clientY;
  }
  function up(e: PointerEvent) {
    if (startX === null) return;
    const dx = e.clientX - startX;
    const dy = e.clientY - startY;
    startX = null;
    if (Math.abs(dx) > 40 && Math.abs(dx) > Math.abs(dy)) turn(dx < 0 ? 1 : -1);
  }
</script>

<dialog
  bind:this={dialog}
  class="pv"
  aria-label="Document"
  onclose={() => (file = null)}
  {onkeydown}
  onclick={(e) => {
    const t = e.target as HTMLElement;
    if (t === dialog || t.classList.contains('stage')) dialog?.close();
  }}
  data-testid="pdf-viewer"
>
  {#if file && hex}
    <div class="stage" onpointerdown={down} onpointerup={up} role="presentation">
      {#if why}<p class="why">{why}</p>{/if}
      <div class="frame">
        {#if broken}
          <p class="gone" data-testid="pdf-page-gone">
            {#if page > 1 && pages === null}There is no page {page}, or it cannot be drawn right now.{:else}Page {page} cannot be drawn right now.{/if}
            <a href={originalHref(hex)} target="_blank" rel="noopener noreferrer">Open the file</a>
          </p>
        {:else}
          <img
            src={pageHref(hex, page, 1200)}
            alt={`Page ${page} of ${file.name}`}
            class:wait={!loaded}
            data-testid="pdf-page"
            onload={() => (loaded = true)}
            onerror={() => (broken = true)}
          />
        {/if}
      </div>
      <button class="nav prev" type="button" aria-label="Previous page" disabled={!canBack} onclick={() => turn(-1)}>‹</button>
      <button class="nav next" type="button" aria-label="Next page" disabled={!canOn} onclick={() => turn(1)}>›</button>
      <p class="bar"><span class="count" data-testid="pdf-count">Page {page}{pages ? ` of ${pages}` : ''}</span></p>
    </div>
    <aside class="side">
      <h2 class="mono">{file.name}</h2>
      {#if file.caption}<p>{file.caption}</p>{/if}
      <dl>
        <dt>Page</dt>
        <dd>{page}{pages ? ` of ${pages}` : ''}</dd>
        <dt>Size</dt>
        <dd>{sizeText(file.size)}</dd>
        <dt>Versions</dt>
        <dd>{file.versions}{file.versions > 1 ? ' (this is the newest)' : ''}</dd>
      </dl>
      <a href={originalHref(hex)} target="_blank" rel="noopener noreferrer">Open the file</a>
    </aside>
    <button class="x" type="button" aria-label="Close" onclick={() => dialog?.close()}>×</button>
  {/if}
</dialog>

<style>
  .pv {
    width: 100vw;
    max-width: 100vw;
    height: 100dvh;
    max-height: 100dvh;
    margin: 0;
    padding: 0;
    border: 0;
    background: rgb(5 6 8 / 0.94);
    color: var(--text);
  }

  .pv[open] {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 18rem;
  }

  .pv::backdrop {
    background: rgb(5 6 8 / 0.6);
  }

  .stage {
    position: relative;
    display: grid;
    grid-template-rows: auto minmax(0, 1fr) auto;
    place-items: center;
    min-width: 0;
    min-height: 0;
    padding: var(--sp-4) 3.5rem var(--sp-3);
    touch-action: pan-y;
  }

  .why {
    max-width: 48rem;
    margin: 0 0 var(--sp-2);
    color: var(--text-dim);
    font-size: var(--fs-s);
    text-align: center;
  }

  .frame {
    width: 100%;
    height: 100%;
    min-height: 0;
    display: grid;
    place-items: center;
  }

  .frame img {
    max-width: 100%;
    max-height: calc(100dvh - 7rem);
    width: auto;
    height: auto;
    background: #fff;
    border-radius: var(--radius-s);
  }

  .frame img.wait {
    min-width: 12rem;
    min-height: 16rem;
    opacity: 0.4;
  }

  .gone {
    display: grid;
    gap: var(--sp-2);
    place-items: center;
    max-width: 24rem;
    padding: var(--sp-4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
    text-align: center;
  }

  .bar {
    margin: var(--sp-2) 0 0;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .count {
    font-family: var(--font-mono);
  }

  .nav,
  .x {
    position: absolute;
    display: grid;
    place-items: center;
    width: 44px;
    height: 44px;
    border: 1px solid var(--line-strong);
    border-radius: 50%;
    background: rgb(21 25 34 / 0.8);
    color: var(--text);
    font-size: 1.6rem;
    line-height: 1;
    cursor: pointer;
  }

  .nav:disabled {
    opacity: 0.35;
    cursor: default;
  }

  .nav {
    top: 50%;
    transform: translateY(-50%);
  }

  .prev {
    left: var(--sp-2);
  }

  .next {
    right: var(--sp-2);
  }

  .x {
    top: var(--sp-3);
    right: calc(18rem + var(--sp-3));
  }

  .nav:focus-visible,
  .x:focus-visible {
    outline: 2px solid var(--live);
  }

  .side {
    overflow: auto;
    padding: var(--sp-4);
    border-left: 1px solid var(--line);
    background: var(--ink-2);
    font-size: var(--fs-s);
  }

  .side h2 {
    margin: 0 0 var(--sp-2);
    font-family: var(--font-mono);
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }

  .side p {
    margin: 0 0 var(--sp-2);
  }

  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: var(--sp-1) var(--sp-3);
    margin: var(--sp-3) 0;
  }

  dt {
    color: var(--text-dim);
  }

  dd {
    margin: 0;
  }

  @media (max-width: 760px) {
    .pv[open] {
      grid-template-columns: minmax(0, 1fr);
    }

    .side {
      display: none;
    }

    .stage {
      padding: 3.5rem var(--sp-2) var(--sp-4);
    }

    .x {
      right: var(--sp-3);
    }

    .nav {
      top: auto;
      bottom: var(--sp-3);
      transform: none;
    }
  }
</style>
