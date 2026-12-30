<script lang="ts">
  // Markdown text drawn as plain elements by lib/markdown.ts, for every page
  // that shows some (tickets, files, articles, help, status updates): no HTML is built from the text, and a link
  // is kept only when its address is http, https or one of our own pages.
  import { blocks, type Block, type Figure, type Span } from './markdown';
  import Linked from './Linked.svelte';
  import { groupKey, type Layout, type Leaf, type Piece } from './markPlace';
  import Picture from './Picture.svelte';
  import type { Pictures } from './codex';

  let {
    source,
    anchor,
    boxed = false,
    dots = {},
    marking,
    pictures,
    wide = false,
    ids = true,
    breaks = false,
  }: {
    source: string;
    /** Gives each heading the id `anchor` + its place, for links to it. */
    anchor?: string;
    /** Draws each `##` part in a box of its own, with its `###` parts apart inside it (GEM, FT-706). */
    boxed?: boolean;
    /** A colour dot before the heading with this id. */
    dots?: Record<string, string>;
    /**
     * Marks over the text (GEM, FT-716). With it, every piece of text is drawn as an
     * element that knows where it is in the page text (`data-o`), and the marked
     * stretches are drawn inside the render, so a new render can never lose them.
     * Without it the text is drawn exactly as before.
     */
    marking?: { layout: Layout; plan: Map<Leaf, Piece[]> };
    /**
     * With it, picture lines (`![caption](file:name.jpg)`) and `:::gallery`
     * blocks are drawn as pictures from the item's own attachments. Without it
     * those lines are plain text, as before.
     */
    pictures?: Pictures;
    /** No 640 px cap: the article reader sets the measure itself. */
    wide?: boolean;
    /** Record ids and bare web addresses in the words are links (FT-1677, FT-2010). */
    ids?: boolean;
    /** Each line of a paragraph stays a line, for text typed as lines (comments). */
    breaks?: boolean;
  } = $props();
  const idOf = (i: number) => (anchor === undefined ? undefined : `${anchor}${i}`);
  const list = $derived(blocks(source, { figures: pictures !== undefined, breaks }));

  type Placed = { b: Block; i: number };
  /** The blocks as boxes of parts. The first box and the first part of a box may have no heading. */
  const boxes = $derived.by(() => {
    const out: Placed[][][] = [[[]]];
    list.forEach((b, i) => {
      if (b.t === 'h' && b.level < 3) out.push([[]]);
      else if (b.t === 'h') out.at(-1)!.push([]);
      out.at(-1)!.at(-1)!.push({ b, i });
    });
    return out;
  });

  /** A table cell with a sentence in it, which needs room to read. */
  const isLong = (cell: Span[]) => cell.reduce((n, s) => n + (s.t === 'br' ? 0 : s.text.length), 0) > 40;
</script>

{#snippet note(x: { n: number; id: string })}<button type="button" class="nn" data-n={x.n} data-note={x.id} aria-label={`Note ${x.n}`}></button>{/snippet}

<!-- a list item; a leading `[ ]` or `[x]` is drawn as a tick box (not where marks count the characters) -->
{#snippet item(it: Span[], key: string)}
  {@const first = it[0]}
  {@const box = !marking && first?.t === 'text' ? /^\[([ xX])\](?: |$)/.exec(first.text) : null}
  {#if box && first?.t === 'text'}
    <span class="tick" role="img" aria-label={box[1] === ' ' ? 'Not done' : 'Done'}>{box[1] === ' ' ? '☐' : '☑'}</span>
    {@render spans([{ t: 'text', text: first.text.slice(box[0].length) }, ...it.slice(1)], key)}
  {:else}{@render spans(it, key)}{/if}
{/snippet}

<!-- one line: a space between the tags would be a space in the text, and the places in it would be wrong -->
{#snippet runs(ps: Piece[], inside: boolean)}
  {#each ps as p, i (i)}{#if p.cls}<span class={p.cls} data-m={p.ids}>{p.t}</span>{:else}{p.t}{/if}{#if inside && p.num}{@render note(p.num)}{/if}{/each}
{/snippet}

<!-- the number of a note sits after a code, bold, italic or link piece: a button may not be inside a link -->
{#snippet after(ps: Piece[])}
  {#each ps as p, i (i)}{#if p.num}{@render note(p.num)}{/if}{/each}
{/snippet}

{#snippet spans(items: Span[], key: string)}
  {@const lay = marking?.layout.groups.get(key)}
  {#each items as s, i (i)}
    {@const leaf = lay?.[i]}
    {#if s.t === 'br'}<br />
    {:else if leaf && marking}
      {@const ps = marking.plan.get(leaf) ?? [{ t: leaf.t, cls: '', ids: '', num: null }]}
      {#if s.t === 'code'}<code data-o={leaf.o}>{@render runs(ps, false)}</code>{@render after(ps)}
      {:else if s.t === 'strong'}<strong data-o={leaf.o}>{@render runs(ps, false)}</strong>{@render after(ps)}
      {:else if s.t === 'em'}<em data-o={leaf.o}>{@render runs(ps, false)}</em>{@render after(ps)}
      {:else if s.t === 'link'}<a href={s.href} rel="noopener noreferrer" data-o={leaf.o}>{@render runs(ps, false)}</a>{@render after(ps)}
      {:else}<span data-o={leaf.o}>{@render runs(ps, true)}</span>{/if}
    {:else if s.t === 'code'}<code>{s.text}</code>
    {:else if s.t === 'strong'}<strong>{#if ids}<Linked text={s.text} />{:else}{s.text}{/if}</strong>
    {:else if s.t === 'em'}<em>{#if ids}<Linked text={s.text} />{:else}{s.text}{/if}</em>
    {:else if s.t === 'link'}<a href={s.href} rel="noopener noreferrer">{s.text}</a>
    {:else if ids}<Linked text={s.text} />
    {:else}{s.text}{/if}
  {/each}
{/snippet}

{#snippet figure(f: Figure, size: 'fig' | 'thumb')}
  {@const pic = pictures?.find(f.file)}
  <figure class={size}>
    {#if pic && pictures}
      <button type="button" class="zoom" aria-label={`Open ${f.caption || pic.name} larger`} onclick={() => pictures.open(pic.name)}>
        <Picture hex={pic.hex} alt={f.caption || pic.name} width={size === 'fig' ? 1200 : 400} fit={size === 'fig' ? 'natural' : 'cover'} />
      </button>
    {:else}
      <!-- the text names a file that is not attached: said plainly, never a stand-in picture -->
      <span class="nofile">No picture named <span class="mono">{f.file}</span> is attached</span>
    {/if}
    {#if f.caption}<figcaption>{f.caption}</figcaption>{/if}
  </figure>
{/snippet}

{#snippet block(b: Block, i: number)}
  {#if b.t === 'h'}
    {@const dot = dots[`${anchor}${i}`]}
    {#if b.level === 1}<h2 id={idOf(i)}>{@render spans(b.spans, groupKey(i))}</h2>
    {:else if b.level === 2}<h3 id={idOf(i)}>{@render spans(b.spans, groupKey(i))}</h3>
    {:else}<h4 id={idOf(i)}>{#if dot}<i class="dot" data-tone={dot} aria-hidden="true"></i>{/if}{@render spans(b.spans, groupKey(i))}</h4>{/if}
  {:else if b.t === 'p'}<p>{@render spans(b.spans, groupKey(i))}</p>
  {:else if b.t === 'ul'}<ul>{#each b.items as it, j (j)}<li>{@render item(it, groupKey(i, j))}</li>{/each}</ul>
  {:else if b.t === 'ol'}<ol>{#each b.items as it, j (j)}<li>{@render item(it, groupKey(i, j))}</li>{/each}</ol>
  {:else if b.t === 'quote'}<blockquote>{@render spans(b.spans, groupKey(i))}</blockquote>
  {:else if b.t === 'table'}
    <!-- a wide table scrolls inside its own box; the box takes the keyboard so arrow keys can scroll it -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="tablebox" role="region" aria-label="Table" tabindex="0">
      <table>
        <thead>
          <tr>{#each b.head as c, j (j)}<th scope="col" data-align={b.align[j]}>{@render spans(c, groupKey(i, 'h', j))}</th>{/each}</tr>
        </thead>
        <tbody>
          {#each b.rows as r, k (k)}
            <tr>{#each r as c, j (j)}<td data-align={b.align[j]} class:long={isLong(c)}>{@render spans(c, groupKey(i, k, j))}</td>{/each}</tr>
          {/each}
        </tbody>
      </table>
    </div>
  {:else if b.t === 'figs'}
    <div class="figs" data-n={Math.min(b.items.length, 3)} data-testid="figures">{#each b.items as f, j (j)}{@render figure(f, 'fig')}{/each}</div>
  {:else if b.t === 'gallery'}
    <div class="gallery" data-testid="gallery">{#each b.items as f, j (j)}{@render figure(f, 'thumb')}{/each}</div>
  {:else}<pre>{b.text}</pre>{/if}
{/snippet}

<div class="md" class:wide>
  {#if boxed}
    {#each boxes as parts, n (n)}
      {@const head = n > 0 ? parts[0]![0] : undefined}
      {@const rest = parts[0]!.slice(head ? 1 : 0)}
      {#if head}
        <section class="box">
          {@render block(head.b, head.i)}
          {#if rest.length > 0}<div class="part">{#each rest as p (p.i)}{@render block(p.b, p.i)}{/each}</div>{/if}
          {#each parts.slice(1) as part (part[0]!.i)}
            <div class="part">{#each part as p (p.i)}{@render block(p.b, p.i)}{/each}</div>
          {/each}
        </section>
      {:else}
        {#each parts as part, k (k)}{#each part as p (p.i)}{@render block(p.b, p.i)}{/each}{/each}
      {/if}
    {/each}
  {:else}
    {#each list as b, i (i)}{@render block(b, i)}{/each}
  {/if}
</div>

<style>
  .md {
    width: 100%;
    max-width: 640px;
    font-size: var(--fs-m);
    line-height: 1.6;
    overflow-wrap: anywhere;
  }

  .md :global(h2),
  .md :global(h3),
  .md :global(h4) {
    margin: var(--sp-4) 0 var(--sp-2);
  }

  .md.wide {
    max-width: none;
  }

  /* pictures (Codex C1): white behind them, as most product photos and drawings are drawn on white */
  .figs {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--sp-3);
    align-items: start;
    max-width: 46rem;
    margin: var(--sp-1) 0 var(--sp-4);
  }

  .figs[data-n='1'] {
    max-width: 30rem;
  }

  .figs[data-n='2'] {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }

  .figs[data-n='3'] {
    grid-template-columns: repeat(3, minmax(0, 1fr));
  }

  .gallery {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(8.5rem, 1fr));
    gap: var(--sp-2);
    max-width: 46rem;
    margin: var(--sp-1) 0 var(--sp-4);
  }

  figure {
    margin: 0;
    overflow: hidden;
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
    background: var(--ink-2);
  }

  .zoom {
    display: block;
    width: 100%;
    padding: 0;
    border: 0;
    background: #fff;
    cursor: zoom-in;
  }

  .thumb .zoom {
    aspect-ratio: 4 / 3;
  }

  .zoom:focus-visible {
    outline: 2px solid var(--live);
    outline-offset: -2px;
  }

  figcaption {
    padding: var(--sp-2) var(--sp-3);
    border-top: 1px solid var(--line);
    color: var(--text-dim);
    font-size: var(--fs-xs);
    line-height: 1.4;
  }

  .thumb figcaption {
    padding: var(--sp-1) var(--sp-2);
  }

  .nofile {
    display: grid;
    place-items: center;
    min-height: 6rem;
    padding: var(--sp-3);
    color: var(--text-dim);
    font-size: var(--fs-xs);
    text-align: center;
    background: var(--ink-3);
  }

  .nofile .mono {
    font-family: var(--font-mono);
  }

  @container (max-width: 560px) {
    .figs[data-n='2'],
    .figs[data-n='3'] {
      grid-template-columns: minmax(0, 1fr);
    }
  }

  .md :global(p),
  .md :global(ul),
  .md :global(ol),
  .md :global(blockquote),
  .md :global(pre) {
    margin: 0 0 var(--sp-3);
  }

  .md :global(ul),
  .md :global(ol) {
    padding-left: var(--sp-5);
  }

  .md :global(blockquote) {
    padding-left: var(--sp-3);
    border-left: 2px solid var(--line-strong);
    color: var(--text-dim);
  }

  .md :global(pre) {
    padding: var(--sp-3);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    border: 1px solid var(--line);
    overflow-x: auto;
    font-family: var(--font-mono);
    font-size: var(--fs-s);
    white-space: pre;
  }

  .md :global(code) {
    font-family: var(--font-mono);
    font-size: 0.92em;
    padding: 0 var(--sp-1);
    border-radius: 4px;
    background: var(--ink-3);
  }

  .box {
    margin: var(--sp-5) 0;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: color-mix(in srgb, var(--ink-3) 45%, transparent);
  }

  .box > :global(:is(h2, h3)) {
    margin: 0;
    padding: var(--sp-3) var(--sp-4);
    border-bottom: 1px solid color-mix(in srgb, var(--live) 40%, transparent);
    border-radius: calc(var(--radius-s) - 1px) calc(var(--radius-s) - 1px) 0 0;
    background: var(--live-soft);
    box-shadow: inset 4px 0 0 var(--live);
    color: var(--live);
    font-size: 1.35em;
    line-height: 1.3;
  }

  .part {
    padding: var(--sp-4) var(--sp-4) var(--sp-1);
  }

  .part + .part {
    border-top: 1px solid var(--line-strong);
  }

  .part > :global(h4) {
    margin-top: 0;
    font-size: 1.1em;
  }

  .dot {
    display: inline-block;
    width: 11px;
    height: 11px;
    margin-right: var(--sp-2);
    border-radius: 50%;
    background: var(--text-faint);
  }

  .dot[data-tone='todo'] {
    background: var(--todo);
  }

  .dot[data-tone='active'] {
    background: var(--doing);
  }

  .dot[data-tone='waiting'] {
    background: var(--needs);
  }

  .dot[data-tone='done'] {
    background: var(--up);
  }

  .tablebox {
    max-width: 100%;
    width: fit-content;
    margin: 0 0 var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    overflow-x: auto;
  }

  .tablebox:focus-visible {
    outline: 2px solid var(--live);
    outline-offset: 2px;
  }

  table {
    border-collapse: collapse;
    font-size: var(--fs-s);
    line-height: 1.45;
  }

  /* whole words: a narrow screen scrolls the table, it does not cut words into letters */
  th,
  td {
    min-width: 5ch;
    max-width: 40ch;
    padding: var(--sp-2) var(--sp-3);
    text-align: left;
    vertical-align: top;
    overflow-wrap: break-word;
  }

  td.long {
    min-width: 24ch;
  }

  th {
    background: var(--ink-3);
    font-weight: 600;
  }

  tbody tr {
    border-top: 1px solid var(--line);
  }

  th + th,
  td + td {
    border-left: 1px solid var(--line);
  }

  [data-align='center'] {
    text-align: center;
  }

  [data-align='right'] {
    text-align: right;
  }

  /* marks over the text (FT-716): colours are fixed, so a mark reads the same in every theme */
  .md :global(.mk) {
    border-radius: 3px;
    color: inherit;
    -webkit-box-decoration-break: clone;
    box-decoration-break: clone;
  }

  .md :global(.mk.n) {
    background: rgb(255 214 70 / 0.18);
    border-bottom: 2px dotted #ffd646;
  }

  .md :global(.mk.y) {
    background: rgb(255 214 70 / 0.36);
  }

  .md :global(.mk.g) {
    background: rgb(61 220 151 / 0.34);
  }

  .md :global(.mk.b) {
    background: rgb(86 156 255 / 0.42);
  }

  .md :global(.mk.u) {
    text-decoration: underline;
    text-decoration-thickness: 2px;
    text-underline-offset: 4px;
    text-decoration-color: #ffd646;
  }

  .md :global(.mk.s) {
    font-weight: 750;
  }

  .md :global(.mk.flash) {
    outline: 2px solid var(--live);
    outline-offset: 2px;
  }

  /* the number of a note: its text is drawn by CSS, so a copy never holds it */
  .md :global(.nn) {
    position: relative;
    display: inline-grid;
    place-items: center;
    width: 17px;
    height: 17px;
    margin: 0 2px 0 4px;
    padding: 0;
    border: 0;
    border-radius: 50%;
    background: #ffd646;
    color: #14161c;
    font: 700 11px/1 var(--font);
    vertical-align: 2px;
    cursor: pointer;
    -webkit-user-select: none;
    user-select: none;
  }

  .md :global(.nn)::after {
    content: attr(data-n);
  }

  .md :global(.nn.flash) {
    outline: 2px solid var(--live);
    outline-offset: 2px;
  }

  @media (pointer: coarse) {
    .md :global(.nn)::before {
      content: '';
      position: absolute;
      inset: -14px;
    }
  }

  @media print {
    .md :global(.nn) {
      display: none;
    }
  }
</style>
