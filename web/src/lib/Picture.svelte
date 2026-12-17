<script lang="ts">
  // One attached picture, drawn from a size variant the server makes
  // (/api/v1/blob/<hex>?w=400|1200). When the server has no variant (no
  // preview worker, busy, an old server) the original file is drawn instead,
  // once; when that fails too, a plain tile says so. Never a placeholder
  // picture (RL-16).
  import { originalHref, variantHref, type Width } from './codex';

  let {
    hex,
    alt,
    width = 400,
    eager = false,
    fit = 'natural',
  }: {
    hex: string;
    /** Words for a screen reader: the caption, or the file name. */
    alt: string;
    /** The variant to ask for; `0` is the original file. */
    width?: Width | 0;
    /** Load at once (the hero) instead of when scrolled near. */
    eager?: boolean;
    /** natural: full width, its own height; contain or cover: fills its box. */
    fit?: 'natural' | 'contain' | 'cover';
  } = $props();

  /** 0: the variant, 1: the original, 2: neither came. */
  let step = $state(0);
  $effect(() => {
    // a new picture starts again from its variant
    void hex;
    void width;
    step = 0;
  });
  const src = $derived(step === 0 && width ? variantHref(hex, width) : originalHref(hex));
</script>

{#if step < 2}
  <img
    class={fit}
    {src}
    {alt}
    loading={eager ? 'eager' : 'lazy'}
    decoding="async"
    onerror={() => (step = step === 0 && width ? 1 : 2)}
  />
{:else}
  <span class="gone" role="img" aria-label={`${alt}: the picture could not be loaded`}>Picture did not load</span>
{/if}

<style>
  img {
    display: block;
    width: 100%;
    height: auto;
  }

  img.contain,
  img.cover {
    height: 100%;
    object-fit: contain;
  }

  img.cover {
    object-fit: cover;
  }

  .gone {
    display: grid;
    place-items: center;
    width: 100%;
    height: 100%;
    min-height: 4rem;
    padding: var(--sp-2);
    color: var(--text-dim);
    font-size: var(--fs-xs);
    text-align: center;
    background: var(--ink-3);
  }
</style>
