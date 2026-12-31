<script lang="ts">
  // The Codex lightbox (C1, FT-1028): every picture on the page, one at a
  // time, large. Arrow keys, the side buttons or a swipe go through them;
  // Escape, the close button or a click outside the picture closes it. A
  // native modal dialog, so focus stays inside and comes back after. The side
  // panel says what the file is: name, caption, version, who added it, size,
  // and a link to the original.
  import { explain } from './bulk';
  import { originalHref, type Pic } from './codex';
  import { sizeText } from './item';
  import Picture from './Picture.svelte';

  let {
    pics,
    at = $bindable(-1),
    oncover,
  }: {
    pics: readonly Pic[];
    at?: number;
    /** Make this file the article's cover; absent, no button is drawn. The first picture is the cover now. */
    oncover?: (name: string) => Promise<void>;
  } = $props();

  let saving = $state(false);
  let failed = $state<{ name: string; why: string } | null>(null);
  async function cover(name: string) {
    saving = true;
    failed = null;
    try {
      await oncover?.(name);
    } catch (e) {
      failed = { name, why: explain(e) };
    }
    saving = false;
  }

  let dialog: HTMLDialogElement | undefined = $state();
  const pic = $derived(at >= 0 ? (pics[at] ?? null) : null);
  const day = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium' });

  $effect(() => {
    if (!dialog) return;
    if (pic && !dialog.open) dialog.showModal();
    else if (!pic && dialog.open) dialog.close();
  });

  const step = (d: number) => {
    if (pics.length) at = (at + d + pics.length) % pics.length;
  };

  function onkeydown(e: KeyboardEvent) {
    if (e.key === 'ArrowRight') {
      e.preventDefault();
      step(1);
    } else if (e.key === 'ArrowLeft') {
      e.preventDefault();
      step(-1);
    }
  }

  // a sideways swipe of more than 40 px goes to the next or the previous picture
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
    if (Math.abs(dx) > 40 && Math.abs(dx) > Math.abs(dy)) step(dx < 0 ? 1 : -1);
  }
</script>

<dialog
  bind:this={dialog}
  class="lb"
  aria-label="Pictures"
  onclose={() => (at = -1)}
  {onkeydown}
  onclick={(e) => {
    // a click on the dark backdrop (the dialog itself or the stage), not on the picture or the panel
    const t = e.target as HTMLElement;
    if (t === dialog || t.classList.contains('stage')) dialog?.close();
  }}
  data-testid="lightbox"
>
  {#if pic}
    <div class="stage" onpointerdown={down} onpointerup={up} role="presentation">
      <div class="frame"><Picture hex={pic.hex} alt={pic.caption || pic.name} width={0} fit="contain" eager /></div>
      {#if pics.length > 1}
        <button class="nav prev" type="button" aria-label="Previous picture" onclick={() => step(-1)}>‹</button>
        <button class="nav next" type="button" aria-label="Next picture" onclick={() => step(1)}>›</button>
      {/if}
      <p class="bar">
        <span class="count">{at + 1} of {pics.length}</span>
        {#if pic.caption}<span class="cap">{pic.caption}</span>{/if}
        {#if oncover && at > 0}
          <button class="btn btn-quiet" type="button" data-testid="use-cover" title="No Face ID or Touch ID needed" disabled={saving} onclick={() => void cover(pic.name)}>{saving ? 'Saving…' : 'Use as cover'}</button>
        {/if}
      </p>
      {#if failed?.name === pic.name}<p class="bar" role="alert">{failed.why}</p>{/if}
    </div>
    <aside class="side">
      <h2 class="mono">{pic.name}</h2>
      {#if pic.caption}<p>{pic.caption}</p>{/if}
      <dl>
        <dt>Picture</dt>
        <dd>{at + 1} of {pics.length} on this page</dd>
        <dt>Version</dt>
        <dd>{pic.file.versions} of {pic.file.versions}{pic.file.versions > 1 ? ' (newest)' : ''}</dd>
        <dt>Added</dt>
        <dd>{day.format(new Date(pic.file.at))} by {pic.file.by}</dd>
        <dt>Size</dt>
        <dd>{sizeText(pic.file.size)}, {pic.file.mime}</dd>
      </dl>
      <a href={originalHref(pic.hex)} target="_blank" rel="noopener noreferrer">Open the original</a>
    </aside>
    <button class="x" type="button" aria-label="Close" onclick={() => dialog?.close()}>×</button>
  {/if}
</dialog>

<style>
  .lb {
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

  .lb[open] {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 18rem;
  }

  .lb::backdrop {
    background: rgb(5 6 8 / 0.6);
  }

  .stage {
    position: relative;
    display: grid;
    grid-template-rows: minmax(0, 1fr) auto auto;
    place-items: center;
    min-width: 0;
    min-height: 0;
    padding: var(--sp-5) 3.5rem var(--sp-3);
    touch-action: pan-y;
  }

  .frame {
    width: 100%;
    height: 100%;
    min-height: 0;
    display: grid;
    place-items: center;
  }

  /* white behind the picture: most are drawn on white */
  .frame :global(img) {
    max-width: 100%;
    max-height: calc(100dvh - 6rem);
    width: auto;
    height: auto;
    background: #fff;
    border-radius: var(--radius-s);
  }

  .bar {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    align-items: center;
    gap: var(--sp-3);
    margin: var(--sp-2) 0 0;
    color: var(--text-dim);
    font-size: var(--fs-s);
    text-align: center;
  }

  .count {
    font-family: var(--font-mono);
    white-space: nowrap;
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
    overflow-wrap: anywhere;
  }

  /* a phone: the picture takes the whole screen; the caption sits under it */
  @media (max-width: 760px) {
    .lb[open] {
      grid-template-columns: minmax(0, 1fr);
    }

    .side {
      display: none;
    }

    .stage {
      padding: 3.5rem var(--sp-2) calc(44px + var(--sp-4));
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
