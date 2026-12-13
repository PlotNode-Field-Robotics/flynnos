<script lang="ts">
  // Markdown text drawn as plain elements by lib/markdown.ts, for every page
  // that shows some (tickets, files, articles, help, status updates): no HTML is built from the text, and a link
  // is kept only when its address is http, https or one of our own pages.
  import { blocks, type Span } from './markdown';

  let { source, anchor }: { source: string; /** Gives each heading the id `anchor` + its place, for links to it. */ anchor?: string } = $props();
  const idOf = (i: number) => (anchor === undefined ? undefined : `${anchor}${i}`);
  const list = $derived(blocks(source));

  /** A table cell with a sentence in it, which needs room to read. */
  const isLong = (cell: Span[]) => cell.reduce((n, s) => n + (s.t === 'br' ? 0 : s.text.length), 0) > 40;
</script>

{#snippet spans(items: Span[])}
  {#each items as s, i (i)}
    {#if s.t === 'code'}<code>{s.text}</code>
    {:else if s.t === 'strong'}<strong>{s.text}</strong>
    {:else if s.t === 'em'}<em>{s.text}</em>
    {:else if s.t === 'link'}<a href={s.href} rel="noopener noreferrer">{s.text}</a>
    {:else if s.t === 'br'}<br />
    {:else}{s.text}{/if}
  {/each}
{/snippet}

<div class="md">
  {#each list as b, i (i)}
    {#if b.t === 'h'}
      {#if b.level === 1}<h2 id={idOf(i)}>{@render spans(b.spans)}</h2>
      {:else if b.level === 2}<h3 id={idOf(i)}>{@render spans(b.spans)}</h3>
      {:else}<h4 id={idOf(i)}>{@render spans(b.spans)}</h4>{/if}
    {:else if b.t === 'p'}<p>{@render spans(b.spans)}</p>
    {:else if b.t === 'ul'}<ul>{#each b.items as it, j (j)}<li>{@render spans(it)}</li>{/each}</ul>
    {:else if b.t === 'ol'}<ol>{#each b.items as it, j (j)}<li>{@render spans(it)}</li>{/each}</ol>
    {:else if b.t === 'quote'}<blockquote>{@render spans(b.spans)}</blockquote>
    {:else if b.t === 'table'}
      <!-- a wide table scrolls inside its own box; the box takes the keyboard so arrow keys can scroll it -->
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div class="tablebox" role="region" aria-label="Table" tabindex="0">
        <table>
          <thead>
            <tr>{#each b.head as c, j (j)}<th scope="col" data-align={b.align[j]}>{@render spans(c)}</th>{/each}</tr>
          </thead>
          <tbody>
            {#each b.rows as r, k (k)}
              <tr>{#each r as c, j (j)}<td data-align={b.align[j]} class:long={isLong(c)}>{@render spans(c)}</td>{/each}</tr>
            {/each}
          </tbody>
        </table>
      </div>
    {:else}<pre>{b.text}</pre>{/if}
  {/each}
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
</style>
