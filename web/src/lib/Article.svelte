<script lang="ts">
  // The reader view of a Codex article (CDX-n): a reading column of about 640 px,
  // an attachment strip, the claims with a visible mark each, and the versions.
  // Read only. The body is Markdown text from the server, turned into plain
  // elements by lib/markdown.ts: no HTML is ever built from data, and nothing
  // is drawn that the server did not send (RL-16).
  import { blocks, type Span } from './markdown';
  import { MARK, PROV, sizeText, WHAT, type ArticleApplies, type ArticleView } from './item';

  let { article }: { article: ArticleView } = $props();

  const day = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium' });
  const when = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

  const body = $derived(article.body ? blocks(article.body) : []);
  const notes = $derived(article.notes ? blocks(article.notes) : []);

  function appliesText(a: ArticleApplies): string {
    const parts: string[] = [];
    if (a.model) parts.push(a.model);
    if (a.hw_rev) parts.push(`rev ${a.hw_rev}`);
    if (a.firmware) parts.push(`firmware ${a.firmware}`);
    return parts.join(', ');
  }
  const wholeApplies = $derived(appliesText(article.applies));
</script>

{#snippet spans(list: Span[])}
  {#each list as s, i (i)}
    {#if s.t === 'code'}<code>{s.text}</code>
    {:else if s.t === 'strong'}<strong>{s.text}</strong>
    {:else if s.t === 'em'}<em>{s.text}</em>
    {:else if s.t === 'link'}<a href={s.href} rel="noopener noreferrer">{s.text}</a>
    {:else}{s.text}{/if}
  {/each}
{/snippet}

{#snippet md(list: ReturnType<typeof blocks>)}
  {#each list as b, i (i)}
    {#if b.t === 'h'}
      {#if b.level === 1}<h2>{@render spans(b.spans)}</h2>
      {:else if b.level === 2}<h3>{@render spans(b.spans)}</h3>
      {:else}<h4>{@render spans(b.spans)}</h4>{/if}
    {:else if b.t === 'p'}<p>{@render spans(b.spans)}</p>
    {:else if b.t === 'ul'}<ul>{#each b.items as it, j (j)}<li>{@render spans(it)}</li>{/each}</ul>
    {:else if b.t === 'ol'}<ol>{#each b.items as it, j (j)}<li>{@render spans(it)}</li>{/each}</ol>
    {:else if b.t === 'quote'}<blockquote>{@render spans(b.spans)}</blockquote>
    {:else}<pre>{b.text}</pre>{/if}
  {/each}
{/snippet}

<article class="reader" data-testid="article">
  <div class="meta">
    <span class="chip" data-testid="article-type">{article.type}</span>
    {#if article.area}<span class="chip">{article.area}</span>{/if}
    {#if article.pinned}<span class="chip pin">Pinned</span>{/if}
    {#if article.favorite}<span class="chip">Starred</span>{/if}
    {#if article.label}<span class="chip">{article.label}</span>{/if}
    {#each article.tags as t (t)}<span class="tag">{t}</span>{/each}
  </div>

  {#if article.why}<p class="why" data-testid="article-why">{article.why}</p>{/if}
  {#if wholeApplies}<p class="applies" data-testid="article-applies">Applies to {wholeApplies}</p>{/if}

  {#if article.files.length}
    <section class="strip" aria-labelledby="h-files" data-testid="attachments">
      <h2 id="h-files">Attachments</h2>
      <ul>
        {#each article.files as f (f.name)}
          <li data-file={f.name}>
            <span class="fname">{f.name}</span>
            <span class="hint">{sizeText(f.size)}</span>
            {#if f.versions > 1}
              <span class="ver" data-testid="file-versions" title="The same name again is a new version; this is the newest">
                {f.versions} versions
              </span>
            {:else}
              <span class="hint">1 version</span>
            {/if}
            <span class="hint">added {day.format(new Date(f.at))} by {f.by}</span>
            {#if f.caption}<span class="cap">{f.caption}</span>{/if}
            {#if f.older.length}
              <details>
                <summary>Older versions</summary>
                <ul class="older">
                  {#each f.older as o, i (i)}
                    <li>{sizeText(o.size)}, added {day.format(new Date(o.at))} by {o.by}</li>
                  {/each}
                </ul>
              </details>
            {/if}
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if body.length}
    <div class="column" data-testid="article-body">{@render md(body)}</div>
  {:else}
    <p class="quiet">This article has no body text.</p>
  {/if}

  {#if article.need.length}
    <section class="column" aria-labelledby="h-need">
      <h2 id="h-need">You will need</h2>
      <ul>{#each article.need as n, i (i)}<li>{n}</li>{/each}</ul>
    </section>
  {/if}

  {#if notes.length}
    <section class="column" aria-labelledby="h-notes" data-testid="article-notes">
      <h2 id="h-notes">Notes</h2>
      {@render md(notes)}
    </section>
  {/if}

  {#if article.claims.length}
    <section class="column" aria-labelledby="h-claims">
      <h2 id="h-claims">Claims</h2>
      <ul class="claims">
        {#each article.claims as c, i (i)}
          <li data-testid="claim" data-mark={c.mark ?? 'none'}>
            {#if c.mark}
              <span class="mark" data-mark={c.mark} title={MARK[c.mark].means} data-testid="claim-mark">{MARK[c.mark].word}</span>
            {:else}
              <span class="mark" data-mark="none" title="No mark was recorded" data-testid="claim-mark">Unmarked</span>
            {/if}
            <span class="ctext">{c.text}</span>
            {#if appliesText(c.applies)}<span class="hint">Applies to {appliesText(c.applies)}</span>{/if}
            {#if c.source}<span class="hint">Source: {c.source}</span>{/if}
            {#if c.at}<span class="hint">{day.format(new Date(c.at))}</span>{/if}
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  <section class="column" aria-labelledby="h-versions">
    <h2 id="h-versions">Versions</h2>
    {#if article.versions.length === 0}
      <p class="quiet">No text versions are recorded.</p>
    {:else}
      <ol class="versions" data-testid="versions">
        {#each article.versions as v (v.v)}
          <li data-testid="version-row" data-current={v.v === article.current}>
            <span class="vnum mono">v{v.v}</span>
            <span>{WHAT[v.what] ?? v.what}{v.fields.length ? `: ${v.fields.join(', ')}` : ''}</span>
            <span class="prov" data-prov={v.prov} title={PROV[v.prov].means}>{PROV[v.prov].word}{v.prov === 'flynn' ? '' : `, ${v.by}`}</span>
            <span class="hint">{when.format(new Date(v.t))}</span>
            {#if v.v === article.current}<span class="hint">current</span>{/if}
          </li>
        {/each}
      </ol>
    {/if}
  </section>
</article>

<style>
  .reader {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
  }

  /* the reading column: about 640 px, never wider, shrinks on a phone */
  .column {
    width: 100%;
    max-width: 640px;
    font-size: var(--fs-m);
    line-height: 1.6;
    overflow-wrap: anywhere;
  }

  .column :global(h2),
  .column :global(h3),
  .column :global(h4) {
    margin: var(--sp-4) 0 var(--sp-2);
  }

  .column :global(p),
  .column :global(ul),
  .column :global(ol),
  .column :global(blockquote),
  .column :global(pre) {
    margin: 0 0 var(--sp-3);
  }

  .column :global(ul),
  .column :global(ol) {
    padding-left: var(--sp-5);
  }

  .column :global(blockquote) {
    padding-left: var(--sp-3);
    border-left: 2px solid var(--line-strong);
    color: var(--text-dim);
  }

  .column :global(pre) {
    padding: var(--sp-3);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    border: 1px solid var(--line);
    overflow-x: auto;
    font-family: var(--font-mono);
    font-size: var(--fs-s);
    white-space: pre;
  }

  .column :global(code) {
    font-family: var(--font-mono);
    font-size: 0.92em;
    padding: 0 var(--sp-1);
    border-radius: 4px;
    background: var(--ink-3);
  }

  .meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  .chip,
  .tag {
    padding: 2px var(--sp-2);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .tag {
    border-style: dashed;
  }

  .pin {
    color: var(--live);
    border-color: var(--live);
  }

  .why,
  .applies,
  .hint,
  .quiet {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .why {
    max-width: 640px;
    margin: 0;
  }

  .applies {
    margin: 0;
  }

  .strip {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .strip > ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    gap: var(--sp-3);
    overflow-x: auto;
    padding-bottom: var(--sp-2);
  }

  .strip > ul > li {
    flex: 0 0 auto;
    min-width: 200px;
    max-width: 320px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: var(--sp-2) var(--sp-3);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    border: 1px solid var(--line);
  }

  .fname {
    font-family: var(--font-mono);
    overflow-wrap: anywhere;
  }

  .ver {
    color: var(--live);
    font-size: var(--fs-s);
  }

  .cap {
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }

  .older {
    list-style: none;
    margin: var(--sp-1) 0 0;
    padding: 0;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  summary {
    min-height: 24px;
    color: var(--text-dim);
    font-size: var(--fs-s);
    cursor: pointer;
  }

  .claims,
  .versions {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .claims li {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--sp-1) var(--sp-3);
    padding: var(--sp-2) var(--sp-3);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    border: 1px solid var(--line);
  }

  .ctext {
    flex: 1 1 100%;
    order: 1;
  }

  .claims .mark {
    order: 0;
  }

  .claims .hint {
    order: 2;
  }

  /* the label is always text; colour only backs it up (meaning colours, each for its own meaning) */
  .mark {
    padding: 1px var(--sp-2);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  .mark[data-mark='tested'] {
    color: var(--up);
    border-color: var(--up);
  }

  .mark[data-mark='flynn-saw'] {
    color: var(--live);
    border-color: var(--live);
  }

  .mark[data-mark='disputed'] {
    color: var(--needs);
    border-color: var(--needs);
  }

  .versions li {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--sp-1) var(--sp-3);
    padding-bottom: var(--sp-2);
    border-bottom: 1px solid var(--line);
  }

  .vnum {
    color: var(--live);
  }

  .prov {
    color: var(--text-dim);
    font-size: var(--fs-s);
    border-bottom: 1px dotted var(--line-strong);
  }
</style>
