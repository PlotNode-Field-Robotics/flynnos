<script lang="ts">
  // The history of a Codex article (C6, FT-1033; build brief FT-1027): a
  // timeline of its versions, a word diff between any two (field by field:
  // title, text, claims, files...), an old version read whole with the files
  // it had then, and a rollback.
  //
  // Read from the server only: an old version is GET /items/{id}?at=N, which
  // pins each file to the version attached at that time. A rollback is the
  // server's own op (rollback_article) through the command route: a plan,
  // then its apply, one recorded change that writes a new version (nothing is
  // erased). The server keeps Flynn's own words: it never rolls back past a
  // version he wrote, never a words article, and leaves his pin, star, review
  // receipt and flynn-saw claims as they are. The page only offers what the
  // server allows (`rollback_floor`) and shows the server's words when it says no.
  import Markdown from './Markdown.svelte';
  import { counts, fieldDiffs, type FieldDiff, type VersionText } from './wordDiff';
  import { filesByName, findPicture, hexOf, originalHref, type Pictures } from './codex';
  import { forgottenText, getArticleAt, PROV, sizeText, WHAT, type ArticleAt, type ArticleView } from './item';
  import { failText, saveOp } from './ticketEdit';

  let {
    id,
    v,
    title,
    article,
    onchanged,
  }: {
    id: string;
    /** The item's version token as read (`v:7`): a rollback is pinned to it. */
    v: string;
    title: string;
    article: ArticleView;
    /** Called after a rollback is written, so the page reads the item again. */
    onchanged?: () => void;
  } = $props();

  const when = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });
  const day = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium' });

  const current = $derived(article.current);
  /** The versions a reader can pick: the listed ones (newest first). */
  const listed = $derived(article.versions.map((x) => x.v));
  const floor = $derived(article.rollback_floor);
  const canRollBack = (n: number) => typeof floor === 'number' && n >= floor && n < current;

  // the two versions compared: `from` is picked, `to` is the newest by default
  let from = $state<number | null>(null);
  let to = $state<number | null>(null);
  const toV = $derived(to ?? current);

  // old versions read so far, by number (a version never changes once written)
  let cache = $state<Record<number, ArticleAt>>({});
  let loading = $state(false);
  let loadErr = $state('');

  const nowText = $derived<VersionText>({ title, article });
  const textOf = (n: number): VersionText | null => (n === current ? nowText : cache[n] ? { title: cache[n].title, article: cache[n].article } : null);

  $effect(() => {
    const want = [from, toV].filter((n): n is number => n !== null && n !== current && !cache[n]);
    if (want.length === 0) {
      loading = false;
      return;
    }
    const ac = new AbortController();
    loading = true;
    loadErr = '';
    Promise.all(want.map((n) => getArticleAt(id, n, ac.signal)))
      .then((got) => {
        loading = false;
        const next = { ...cache };
        for (const g of got) next[g.at] = g;
        cache = next;
      })
      .catch(() => {
        if (ac.signal.aborted) return;
        loading = false;
        loadErr = 'Cannot read that version right now. Try again.';
      });
    return () => ac.abort();
  });

  const diffs = $derived.by((): FieldDiff[] | null => {
    if (from === null) return null;
    const a = textOf(Math.min(from, toV));
    const b = textOf(Math.max(from, toV));
    return a && b ? fieldDiffs(a, b) : null;
  });
  const lo = $derived(from === null ? 0 : Math.min(from, toV));
  const hi = $derived(from === null ? 0 : Math.max(from, toV));

  function compare(n: number) {
    from = n;
    to = null;
    whole = false;
    confirmTo = null;
    msg = '';
  }
  function close() {
    from = null;
    to = null;
    whole = false;
  }

  // the old version read whole: its text and the files it had then
  let whole = $state(false);
  const old = $derived(from !== null && from !== current ? cache[from] : undefined);
  const oldByName = $derived(old ? filesByName(old.article.files) : new Map());
  const oldPictures: Pictures = {
    find: (file) => {
      const f = findPicture(oldByName, file);
      const hex = f ? hexOf(f.blob) : null;
      return f && hex ? { hex, name: f.name } : null;
    },
    open: () => {},
  };

  // rollback: asked once on the page, then the server's op
  let confirmTo = $state<number | null>(null);
  let busy = $state(false);
  let msg = $state('');
  let done = $state('');

  async function rollBack(n: number) {
    busy = true;
    msg = '';
    try {
      await saveOp({ op: 'rollback_article', id, to: n, expected_version: v }, `roll back to version ${n} from the Portal`);
      done = `Rolled back: version ${current + 1} reads like version ${n}. Nothing was erased.`;
      confirmTo = null;
      close();
      onchanged?.();
    } catch (e) {
      msg = failText(e).replace('Nothing was saved.', 'Nothing was written.');
    } finally {
      busy = false;
    }
  }

</script>

<section class="body hist" aria-labelledby="a-versions" data-testid="article-history">
  <h2 id="a-versions">History</h2>
  {#if done}<p class="ok" role="status" data-testid="rollback-done">{done}</p>{/if}
  {#if article.versions.length === 0}
    <p class="quiet">No text versions are recorded.</p>
  {:else}
    <ol class="timeline" data-testid="versions">
      {#each article.versions as row (row.v)}
        {@const isNow = row.v === current}
        <li data-testid="version-row" data-current={isNow} class:picked={from === row.v}>
          <span class="dot" data-prov={row.prov} aria-hidden="true"></span>
          <div class="what">
            <span class="vnum mono">v{row.v}</span>
            <span>{WHAT[row.what] ?? row.what}{row.fields.length ? `: ${row.fields.join(', ')}` : ''}</span>
            <span class="prov" data-prov={row.prov} title={PROV[row.prov].means}>{PROV[row.prov].word}{row.prov === 'flynn' ? '' : `, ${row.by}`}</span>
            <span class="hint">{when.format(new Date(row.t))}</span>
            {#if isNow}<span class="hint now">current</span>{/if}
          </div>
          {#if !isNow}
            <div class="acts">
              <button type="button" class="btn" data-testid="compare" aria-pressed={from === row.v} onclick={() => (from === row.v ? close() : compare(row.v))}>
                {from === row.v ? 'Close' : 'Compare'}<span class="sr-only">&nbsp;version {row.v} with the latest</span>
              </button>
              {#if canRollBack(row.v)}
                <button type="button" class="btn" data-testid="rollback" onclick={() => ((confirmTo = row.v), (msg = ''))}>Roll back<span class="sr-only">&nbsp;to version {row.v}</span></button>
              {/if}
            </div>
          {/if}
          {#if confirmTo === row.v}
            <div class="confirm panel" role="group" aria-label={`Roll back to version ${row.v}`} data-testid="rollback-confirm">
              <p>
                Make the page read like <b>v{row.v}</b> again? This writes a new version, v{current + 1}; every version stays in the history. Flynn's
                pin, star, review and the claims he saw are kept.
              </p>
              <div class="acts">
                <button type="button" class="btn primary" disabled={busy} onclick={() => rollBack(row.v)} data-testid="rollback-yes">{busy ? 'Rolling back…' : `Roll back to v${row.v}`}</button>
                <button type="button" class="btn" disabled={busy} onclick={() => ((confirmTo = null), (msg = ''))}>Cancel</button>
              </div>
              {#if msg}<p class="err" role="alert">{msg}</p>{/if}
            </div>
          {/if}
        </li>
      {/each}
    </ol>
    {#if floor === null}
      <p class="hint" data-testid="rollback-none">This is Flynn's own words: it is never rolled back.</p>
    {:else if typeof floor === 'number' && floor > 1}
      <p class="hint" data-testid="rollback-floor">A rollback goes back no further than v{floor}, Flynn's own edit: his words are never undone.</p>
    {/if}
  {/if}

  {#if from !== null}
    <div class="cmp panel" data-testid="diff">
      <div class="cmphead">
        <h3>Changes from v{lo} to v{hi}</h3>
        <label class="pick">
          <span>Compare with</span>
          <select bind:value={to} data-testid="diff-to">
            <option value={null}>v{current} (current)</option>
            {#each listed.filter((n) => n !== from && n !== current) as n (n)}<option value={n}>v{n}</option>{/each}
          </select>
        </label>
      </div>
      {#if loadErr}
        <p class="err" role="alert">{loadErr}</p>
      {:else if loading || !diffs}
        <p class="quiet">Reading the versions…</p>
      {:else if diffs.length === 0}
        <p class="quiet" data-testid="diff-same">The two versions read the same (a change to something not shown here, such as a sensitive field).</p>
      {:else}
        {#each diffs as d (d.field)}
          {@const c = counts(d.pieces)}
          <div class="fd" data-testid="diff-field" data-field={d.field}>
            <h4>{d.label} <span class="hint">{#if c.add}+{c.add}{/if}{#if c.add && c.del}&nbsp;{/if}{#if c.del}−{c.del}{/if}{#if !c.add && !c.del}spacing{/if}</span></h4>
            <p class="words" class:pre={d.field === 'body' || d.field === 'notes' || d.field === 'claims' || d.field === 'files'}>
              {#each d.pieces as p, i (i)}{#if p.t === 'add'}<ins>{p.s}</ins>{:else if p.t === 'del'}<del>{p.s}</del>{:else}<span>{p.s}</span>{/if}{/each}
            </p>
          </div>
        {/each}
      {/if}
      {#if old}
        <button type="button" class="linkish" aria-expanded={whole} onclick={() => (whole = !whole)} data-testid="read-old">
          {whole ? 'Hide' : 'Read'} v{old.at} whole
        </button>
        {#if whole}
          <div class="old" data-testid="old-version">
            <p class="hint">
              v{old.at} as it read on {when.format(new Date(old.t))}, by {PROV[old.prov].word}{old.prov === 'flynn' ? '' : `, ${old.by}`}.
              Its pictures and files are the versions attached then.
            </p>
            {#if old.title}<h3 class="otitle">{old.title}</h3>{/if}
            {#if old.article.why}<p class="quiet">{old.article.why}</p>{/if}
            {#if old.article.body}
              <Markdown source={old.article.body} pictures={oldPictures} />
            {:else}
              <p class="quiet">No text in this version.</p>
            {/if}
            {#if old.article.files.length}
              <h4>Files then</h4>
              <ul class="ofiles">
                {#each old.article.files as f (f.name)}
                  {@const hex = f.forgotten ? null : hexOf(f.blob)}
                  <li>
                    {#if hex}<a href={originalHref(hex)} download={f.name} class="mono">{f.name}</a>{:else}<span class="mono">{f.name}</span>{/if}
                    <span class="hint">{sizeText(f.size)} · added {day.format(new Date(f.at))} by {f.by}{#if f.forgotten} · {forgottenText(f.forgotten.at)}{/if}</span>
                  </li>
                {/each}
              </ul>
            {/if}
          </div>
        {/if}
      {/if}
    </div>
  {/if}
</section>

<style>
  .hist h2 {
    margin: var(--sp-5) 0 var(--sp-3);
  }

  .timeline {
    position: relative;
    display: flex;
    flex-direction: column;
    max-width: 52rem;
    margin: 0;
    padding: 0 0 0 var(--sp-4);
    list-style: none;
    border-left: 1px solid var(--line-strong);
  }

  .timeline li {
    position: relative;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-1) var(--sp-3);
    max-width: none;
    padding: var(--sp-2) 0;
    border-bottom: 1px solid var(--line);
  }

  .timeline li.picked {
    background: var(--live-soft);
  }

  .dot {
    position: absolute;
    left: calc(-1 * var(--sp-4) - 5px);
    top: 1.05rem;
    width: 9px;
    height: 9px;
    border-radius: 50%;
    background: var(--text-faint);
  }

  .dot[data-prov='flynn'] {
    background: var(--up);
  }

  .dot[data-prov='outside'] {
    background: var(--needs);
  }

  .what {
    display: flex;
    flex: 1 1 18rem;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--sp-1) var(--sp-3);
    min-width: 0;
  }

  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .btn {
    min-height: 44px;
    padding: 0.3rem 0.9rem;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    color: var(--text);
    font: inherit;
    font-size: var(--fs-s);
    cursor: pointer;
  }

  .btn[aria-pressed='true'] {
    border-color: var(--live);
    color: var(--live);
  }

  .btn.primary {
    border-color: var(--live);
    background: var(--live);
    color: var(--on-live);
  }

  .btn:disabled {
    opacity: 0.6;
    cursor: default;
  }

  .panel {
    background: var(--ink-2);
    border: 1px solid var(--line);
    border-radius: var(--radius);
  }

  .confirm {
    flex-basis: 100%;
    padding: var(--sp-3);
  }

  .confirm p {
    margin: 0 0 var(--sp-2);
  }

  .cmp {
    max-width: 52rem;
    margin: var(--sp-4) 0 0;
    padding: var(--sp-3) var(--sp-4);
  }

  .cmphead {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2) var(--sp-4);
    margin: 0 0 var(--sp-2);
  }

  .cmphead h3 {
    margin: 0;
    font-size: var(--fs-m);
  }

  .pick {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .pick select {
    min-height: 44px;
    padding: 0 var(--sp-2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: var(--ink-3);
    color: var(--text);
    font: inherit;
    font-size: 16px;
  }

  .fd {
    padding: var(--sp-2) 0;
    border-top: 1px solid var(--line);
  }

  .fd h4,
  .old h4 {
    margin: 0 0 var(--sp-1);
    font-size: var(--fs-s);
    color: var(--text-dim);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }

  .words {
    margin: 0;
    max-width: none;
    overflow-wrap: anywhere;
  }

  .words.pre {
    white-space: pre-wrap;
  }

  ins {
    background: var(--up-soft);
    color: var(--up);
    text-decoration: none;
    border-bottom: 1px solid var(--up);
  }

  del {
    background: var(--down-soft);
    color: var(--down);
    text-decoration: line-through;
  }

  .old {
    margin: var(--sp-2) 0 0;
    padding: var(--sp-3) 0 0;
    border-top: 1px dashed var(--line-strong);
  }

  .otitle {
    margin: var(--sp-2) 0;
  }

  .ofiles {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .ofiles li {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-1) var(--sp-3);
    overflow-wrap: anywhere;
  }

  .linkish {
    min-height: 44px;
    margin-top: var(--sp-2);
    padding: 0;
    border: 0;
    background: none;
    color: var(--live);
    font: inherit;
    cursor: pointer;
  }

  .vnum {
    color: var(--live);
  }

  .mono {
    font-family: var(--font-mono);
  }

  .prov {
    color: var(--text-dim);
    font-size: var(--fs-s);
    border-bottom: 1px dotted var(--line-strong);
  }

  .now {
    color: var(--live);
  }

  .quiet,
  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .ok {
    color: var(--up);
  }

  .err {
    color: var(--down);
  }
</style>
