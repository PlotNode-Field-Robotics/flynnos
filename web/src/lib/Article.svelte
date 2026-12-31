<script lang="ts">
  // The reader view of a Codex article (CDX-n), laid out like a Wikipedia page
  // (Codex C1, FT-1028; build brief FT-1027):
  //
  // - a left rail on a wide box: the contents (the section being read is lit),
  //   where the facts come from (a count per mark), and "show for my unit"
  //   (facts for another model, revision or firmware are dimmed, never hidden);
  // - the header (id, type, area, tags, what it applies to, title, why);
  // - the infobox floating right inside the text: the main picture, its
  //   caption, a strip of the other pictures, and the facts the page holds;
  // - the body, with pictures where the text names them
  //   (`![caption](file:name.jpg)`, `:::gallery`), files, claims, versions;
  // - a lightbox that walks every picture on the page;
  // - PDFs as page pictures (C7, FT-1034): a file card shows page 1 and opens
  //   the page viewer; a claim whose source is an attached PDF opens it, at
  //   the page the source names.
  // - the review bar (Codex C5, FT-1032): whether Flynn has read this version,
  //   and "I've read it", which writes his receipt for exactly the version on
  //   screen (POST /api/v1/items/{id}/reviewed). Any later write by someone
  //   else shows the page as unchecked again; that is the server's to say.
  //
  // Read only apart from that one button. The body is Markdown text from the server, drawn as plain
  // elements by Markdown.svelte: no HTML is ever built from data, and nothing
  // is drawn that the server did not send (RL-16): an article with no
  // pictures shows a plain tile that says so, never a stand-in picture. On a
  // narrow box (a phone, a split pane) the rail drops and the infobox sits
  // above the text.
  import type { Snippet } from 'svelte';
  import ArticleHistory from './ArticleHistory.svelte';
  import CoverSheet from './CoverSheet.svelte';
  import FileMore from './FileMore.svelte';
  import ForgetFile from './ForgetFile.svelte';
  import Lightbox from './Lightbox.svelte';
  import LooseView from './LooseView.svelte';
  import { viewKind } from './looseKind';
  import PdfViewer from './PdfViewer.svelte';
  import PhotoSheet from './PhotoSheet.svelte';
  import PinArticle from './PinArticle.svelte';
  import { isPdf, pageHref, pageOf, pdfFor } from './pdfs';
  import Markdown from './Markdown.svelte';
  import Picture from './Picture.svelte';
  import { blocks, safeHref, type Figure } from './markdown';
  import { sourcesDiffer } from './claims';
  import { itemHref } from './router.svelte';
  import { filesByName, findPicture, hexOf, isPicture, originalHref, pagePictures, type Pictures } from './codex';
  import { ApiFailure, postJson } from './api';
  import { newKey } from './bulk';
  import { saveOp } from './ticketEdit';
  import { MARK, PROV, forgottenText, sizeText, type ArticleApplies, type ArticleClaim, type ArticleFile, type ArticleView, type ClaimMark, type ItemLink, type Prov } from './item';

  let {
    article,
    id,
    title,
    provenance,
    updated,
    links = [],
    attachOrder = [],
    tail,
    tailSections = [],
    v = '',
    onchanged,
    onreviewed,
    version = '',
    onedit,
    pinnable = false,
  }: {
    article: ArticleView;
    id: string;
    /** The item's version token as read (`v:7`): the history's rollback is pinned to it. */
    v?: string;
    /** Called after the history writes a rollback, so the page reads the item again. */
    onchanged?: () => void;
    title: string;
    provenance: { by: string; prov: Prov };
    updated: number;
    /** The item's links, for the infobox's "In FlynnOS" rows. */
    links?: readonly ItemLink[];
    /** The attached files' names in the order they were attached (the hero is the first picture). */
    attachOrder?: readonly string[];
    /** What the item page draws after the article, in the same column (links, history). */
    tail?: Snippet;
    /** The sections `tail` draws, for the contents: the id of each heading and its words. */
    tailSections?: readonly { id: string; label: string }[];
    /** Read the item again after "I've read it" was saved or refused as out of date. */
    onreviewed?: () => void;
    /** The item version on screen (`v:N`); with it, the phone bar can add a photo. */
    version?: string;
    /** Open the edit view (Codex C9); absent, no Edit button is drawn. */
    onedit?: () => void;
    /** Offer Pin / Unpin (the live item page only, never a kept or older copy). */
    pinnable?: boolean;
  } = $props();

  const day = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium' });
  const when = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });
  const ANCHOR = 'a-sec-';

  function appliesText(a: ArticleApplies): string {
    const parts: string[] = [];
    if (a.model) parts.push(a.model);
    if (a.hw_rev) parts.push(`rev ${a.hw_rev}`);
    if (a.firmware) parts.push(`firmware ${a.firmware}`);
    return parts.join(', ');
  }
  const wholeApplies = $derived(appliesText(article.applies));

  // The body's first line is often the title again (`# OWON XDM1241 ...`):
  // the page heading already says it, so that one line is not drawn twice.
  const source = $derived.by(() => {
    const body = article.body ?? '';
    const m = /^\s*#\s+(.+?)\s*(?:\n|$)/.exec(body);
    if (m && title.toLowerCase().startsWith((m[1] ?? '').toLowerCase())) return body.slice(m[0].length);
    return body;
  });
  const list = $derived(blocks(source, { figures: true }));

  /** The attached files' heading: not a second "Files" when the text has one of its own. */
  const filesLabel = $derived(
    list.some((b) => b.t === 'h' && b.level <= 2 && b.spans.map((s) => (s.t === 'br' ? ' ' : s.text)).join('').trim().toLowerCase() === 'files')
      ? 'Attachments'
      : 'Files',
  );

  /** The sections for the contents: the body's top headings, then the parts below it. */
  const sections = $derived.by(() => {
    const out: { id: string; label: string; sub: boolean }[] = [];
    list.forEach((b, i) => {
      if (b.t === 'h' && b.level <= 2) {
        const label = b.spans.map((s) => (s.t === 'br' ? ' ' : s.text)).join('');
        out.push({ id: `${ANCHOR}${i}`, label, sub: false });
      }
    });
    if (otherFiles.length || pics.all.length) out.push({ id: 'a-files', label: filesLabel, sub: false });
    if (article.claims.length) out.push({ id: 'a-claims', label: `Claims (${article.claims.length})`, sub: false });
    out.push({ id: 'a-versions', label: 'History', sub: false });
    for (const t of tailSections) out.push({ ...t, sub: false });
    return out;
  });

  // pictures: the hero, the figures the text shows, then the other attached pictures
  const figures = $derived(list.flatMap((b): Figure[] => (b.t === 'figs' || b.t === 'gallery' ? b.items : [])));
  const pics = $derived(pagePictures(article.files, figures, attachOrder, article.cover));
  const byName = $derived(filesByName(article.files));
  const otherFiles = $derived(article.files.filter((f) => !isPicture(f) || f.forgotten));
  /** The sheet of 'Forget this file' (FT-1554), offered on the item page only. */
  let forgetting = $state<ForgetFile>();
  /** Every stored version of the pictures: they have no row of their own to hold the menu. */
  const storedPictures = $derived(
    article.files
      .filter((f) => isPicture(f) && !f.forgotten)
      .flatMap((f) => [f, ...f.older].filter((v) => !v.forgotten).map((v) => ({ v, name: f.name }))),
  );
  /** The thumbnails under the hero: the next three, then a count of the rest. */
  const THUMBS = 3;
  const thumbs = $derived(pics.all.slice(1, 1 + THUMBS));
  const moreThumbs = $derived(Math.max(0, pics.all.length - 1 - THUMBS));

  let lightAt = $state(-1);
  /** The sheet of 'Change picture' (the live item page only). */
  let choosingCover = $state(false);
  const canCover = $derived(pinnable && version !== '');
  /** 'Use as cover' (the live item page only): one update at the version on screen. */
  async function useAsCover(name: string) {
    try {
      await saveOp({ op: 'update', id, expected_version: version, set: { cover: name } }, 'Flynn chose the cover picture in the Portal');
    } finally {
      // refused or not, the page is read again: a retry then has the current version
      onchanged?.();
    }
    lightAt = -1;
  }
  const openAt = (name: string) => {
    const i = pics.all.findIndex((p) => p.name.toLowerCase() === name.trim().toLowerCase());
    if (i >= 0) lightAt = i;
  };
  const pictures: Pictures = {
    find: (file) => {
      const f = findPicture(byName, file);
      const hex = f ? hexOf(f.blob) : null;
      return f && hex ? { hex, name: f.name } : null;
    },
    open: openAt,
  };

  /** The infobox's heading: the title up to a colon ("OWON XDM1241 bench multimeter"). */
  const boxTitle = $derived(title.split(/:\s/)[0] ?? title);
  // the infobox names a few; the Connected section below lists them all
  const linked = $derived(links.filter((l) => l.id));
  const shownLinks = $derived(linked.slice(0, 5));

  // where the facts come from: a count per mark, in the order of the brief
  const ORDER: ClaimMark[] = ['source-says', 'flynn-saw', 'tested', 'disputed'];
  const tally = $derived(ORDER.map((m) => ({ m, n: article.claims.filter((c) => c.mark === m).length })));
  const unmarked = $derived(article.claims.filter((c) => !c.mark).length);

  // sources differ (C2): pairs of claims about one fact that give different values
  const differs = $derived(sourcesDiffer(article.claims));
  /** For each claim, the other claims it disagrees with. */
  const differsWith = $derived.by(() => {
    const m: Record<number, number[]> = {};
    for (const d of differs) {
      (m[d.a] ??= []).push(d.b);
      (m[d.b] ??= []).push(d.a);
    }
    return m;
  });

  // the claims panel's filter: one mark, sources differ, or all
  type Filter = ClaimMark | 'none' | 'differ' | 'all';
  let filter = $state<Filter>('all');
  const shows = (c: ArticleClaim, i: number) =>
    filter === 'all' || (filter === 'differ' ? i in differsWith : filter === 'none' ? !c.mark : c.mark === filter);
  const chips = $derived<{ f: Filter; label: string; n: number }[]>([
    { f: 'all', label: 'All', n: article.claims.length },
    ...tally.map((t) => ({ f: t.m as Filter, label: MARK[t.m].word, n: t.n })),
    ...(unmarked ? [{ f: 'none' as Filter, label: 'Unmarked', n: unmarked }] : []),
    { f: 'differ', label: 'Sources differ', n: Object.keys(differsWith).length },
  ]);

  /** A claim's source as a link when it is a plain web address (the rest of the words stay text). */
  function sourceLink(src: string): { href: string; text: string; rest: string } | null {
    const m = /^(https?:\/\/\S+)(.*)$/.exec(src.trim());
    const href = m ? safeHref(m[1] ?? '') : null;
    if (!m || !href) return null;
    let host = href;
    try {
      host = new URL(href).host;
    } catch {
      // keep the address as written
    }
    return { href, text: host, rest: (m[2] ?? '').trim() };
  }

  // show for my unit: the values the facts name; any other is dimmed
  type Key = 'model' | 'hw_rev' | 'firmware';
  const KEYS: { k: Key; label: string }[] = [
    { k: 'model', label: 'Model' },
    { k: 'hw_rev', label: 'Hardware revision' },
    { k: 'firmware', label: 'Firmware' },
  ];
  const choices = $derived.by(() => {
    const out: Record<Key, string[]> = { model: [], hw_rev: [], firmware: [] };
    for (const a of [article.applies, ...article.claims.map((c) => c.applies)]) {
      for (const { k } of KEYS) {
        const v = a[k];
        if (v && !out[k].includes(v)) out[k].push(v);
      }
    }
    return out;
  });
  const hasChoices = $derived(KEYS.some(({ k }) => choices[k].length > 0));
  let unit = $state<Record<Key, string>>({ model: '', hw_rev: '', firmware: '' });
  /** A fact for another unit than the one chosen. */
  const otherUnit = (c: ArticleClaim) => KEYS.some(({ k }) => unit[k] !== '' && c.applies[k] !== undefined && c.applies[k] !== unit[k]);

  // the contents: the section whose heading was passed last is lit
  let current = $state('');
  let root: HTMLElement | undefined = $state();
  $effect(() => {
    const ids = sections.map((s) => s.id);
    let frame = 0;
    const look = () => {
      frame = 0;
      let lit = ids[0] ?? '';
      for (const sid of ids) {
        const el = document.getElementById(sid);
        if (el && el.getBoundingClientRect().top < 140) lit = sid;
      }
      current = lit;
    };
    const onScroll = () => {
      if (!frame) frame = requestAnimationFrame(look);
    };
    look();
    // the page scrolls inside the item box, not the window: listen to every scroll
    document.addEventListener('scroll', onScroll, { capture: true, passive: true });
    return () => {
      document.removeEventListener('scroll', onScroll, { capture: true });
      if (frame) cancelAnimationFrame(frame);
    };
  });

  // the PDF viewer: which file, which page, and the claim that opened it
  let pdfOpen = $state<ArticleFile | null>(null);
  let pdfPage = $state(1);
  let pdfWhy = $state('');
  function openPdf(f: ArticleFile, page = 1, why = '') {
    pdfPage = page;
    pdfWhy = why;
    pdfOpen = f;
  }
  // each claim's PDF and page, worked out once per article
  const claimPdf = $derived(
    article.claims.map((c) => {
      const f = c.source ? pdfFor(c.source, article.files.filter((x) => !x.forgotten)) : null;
      return f ? { file: f, page: pageOf(c.source ?? '') } : null;
    }),
  );
  // a thumbnail that fails (often a busy worker, 503) is asked for once more
  // a few seconds later; a second failure shows the plain PDF button
  let thumbGone = $state<Record<string, boolean>>({});
  let thumbTry = $state<Record<string, number>>({});
  function thumbFailed(name: string) {
    const n = thumbTry[name] ?? 0;
    if (n >= 1) {
      thumbGone = { ...thumbGone, [name]: true };
      return;
    }
    thumbGone = { ...thumbGone, [name]: true };
    setTimeout(() => {
      thumbTry = { ...thumbTry, [name]: n + 1 };
      thumbGone = { ...thumbGone, [name]: false };
    }, 4000);
  }

  // the phone bar's camera: the picked photo opens the sheet
  let camera: HTMLInputElement | undefined = $state();
  let photo = $state<File | null>(null);
  let barMenu = $state(false);

  function go(sid: string) {
    document.getElementById(sid)?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  }

  // the review bar: what the claims are, in a few words
  const claimSummary = $derived.by(() => {
    const n = article.claims.length;
    if (!n) return '';
    const marked = tally.filter((t) => t.n > 0);
    let s = `${n} ${n === 1 ? 'claim' : 'claims'}`;
    const only = marked.length === 1 && !unmarked ? marked[0] : undefined;
    if (only) s += `, all “${MARK[only.m].word.toLowerCase()}”`;
    if (differs.length) s += `, ${differs.length} where sources differ`;
    return s;
  });

  type Saving = { phase: 'idle' } | { phase: 'saving' } | { phase: 'saved'; v: number } | { phase: 'stale' } | { phase: 'failed'; why: string };
  let saving = $state<Saving>({ phase: 'idle' });
  // "Saved" holds only for the version it was saved for: once someone else
  // writes a newer one, the button is offered again
  const savedNow = $derived(saving.phase === 'saved' && (saving.v === article.current || article.review?.state === 'checked'));

  async function markRead() {
    const v = article.current;
    saving = { phase: 'saving' };
    try {
      await postJson(`/items/${encodeURIComponent(id)}/reviewed`, { idempotency_key: newKey(), version: v });
      saving = { phase: 'saved', v };
      onreviewed?.();
    } catch (e) {
      if (e instanceof ApiFailure && e.status === 409) {
        saving = { phase: 'stale' };
        onreviewed?.();
      } else {
        saving = { phase: 'failed', why: e instanceof ApiFailure && e.detail ? e.detail : 'The server did not answer.' };
      }
    }
  }
</script>

<div class="art" bind:this={root} data-testid="article">
  <nav class="rail" aria-label="Contents and facts">
    <div class="panel toc">
      <h2 class="h-sec">Contents</h2>
      <ol>
        {#each sections as s (s.id)}
          <li class:on={current === s.id}>
            <a href={`#${s.id}`} aria-current={current === s.id ? 'location' : undefined} onclick={(e) => (e.preventDefault(), go(s.id))}>{s.label}</a>
          </li>
        {/each}
      </ol>
    </div>
    {#if article.claims.length}
      <div class="panel box" data-testid="tally">
        <h2 class="h-sec">Where facts come from</h2>
        <div class="tally">
          {#each tally as t (t.m)}
            <span class="mark" data-mark={t.m} title={MARK[t.m].means}>{MARK[t.m].word}</span><span class="n">{t.n}</span>
          {/each}
          {#if unmarked}<span class="mark" data-mark="none" title="No mark was recorded">Unmarked</span><span class="n">{unmarked}</span>{/if}
          <span class="mark" data-mark="differ" title="Two sources give different values for the same fact (found automatically)">Sources differ</span><span class="n" data-testid="differ-count">{differs.length}</span>
        </div>
      </div>
    {/if}
    {#if hasChoices}
      <div class="panel box setup" data-testid="my-unit">
        <h2 class="h-sec">Show for my unit</h2>
        {#each KEYS as { k, label } (k)}
          {#if choices[k].length}
            <label>
              {label}
              <select bind:value={unit[k]}>
                <option value="">Any</option>
                {#each choices[k] as v (v)}<option value={v}>{v}</option>{/each}
              </select>
            </label>
          {/if}
        {/each}
        <p class="hint">Facts for another unit are dimmed, never hidden.</p>
      </div>
    {/if}
  </nav>

  <div class="main">
    <header class="ahead">
      <div class="ids">
        <span class="mono idn" data-testid="item-id">{id}</span>
        <span class="chip" data-testid="article-type">{article.type}</span>
        {#if article.area}<span class="chip">{article.area}</span>{/if}
        <!-- a tag that only repeats the area is not drawn twice ("solar solar") -->
        {#each article.tags.filter((t) => t.toLowerCase() !== article.area?.toLowerCase()) as t (t)}<span class="chip dash">{t}</span>{/each}
        {#if wholeApplies}<span class="chip" data-testid="article-applies">Applies to {wholeApplies}</span>{/if}
        {#if article.pinned}<span class="chip pin">Pinned</span>{/if}
        {#if article.changed_since_pin}<span class="chip" data-testid="changed-since-pin">changed since you pinned it, by {article.changed_since_pin}</span>{/if}
        {#if article.favorite}<span class="chip">Starred</span>{/if}
        {#if article.label}<span class="chip">{article.label}</span>{/if}
      </div>
      <h1>{title}</h1>
      {#if article.why}<p class="why" data-testid="article-why">{article.why}</p>{/if}
      {#if article.review}
        {@const r = article.review}
        <div class="review" class:checked={r.state === 'checked'} data-testid="review" data-state={r.state} role="group" aria-label="Review">
          <p class="rv-line">
            <span class="byline" data-testid="item-prov" data-prov={provenance.prov}
              >Written by {PROV[provenance.prov].word}{provenance.prov === 'flynn' ? '' : `, ${provenance.by}`} · version {article.current} · updated {when.format(new Date(updated))}</span
            >
            <span class="rv-state" data-testid="review-state">
              {#if r.state === 'checked'}
                {#if r.read}Checked: you read version {r.read}{#if r.read_at}&nbsp;on {day.format(new Date(r.read_at))}{/if}{#if r.read < r.v}, and no one else has changed the text since{/if}.{:else}Checked: all the text is yours.{/if}
              {:else if r.read}
                <strong>Changed since you read it</strong>: you read version {r.read}; {(r.agents ?? []).join(', ') || 'someone else'} changed it from version {r.since ?? r.read + 1}.
              {:else}
                <strong>Not checked by you yet</strong>{#if r.agents?.length}&nbsp;(written by {r.agents.join(', ')}){/if}.
              {/if}
            </span>
            {#if claimSummary}<span class="rv-claims">{claimSummary}.</span>{/if}
          </p>
          <div class="rv-do">
            <button type="button" class="btn btn-quiet" onclick={() => go('a-versions')}>History</button>
            {#if pinnable}<PinArticle {article} {id} {title} {version} onchanged={onreviewed} />{/if}
            {#if r.state === 'unchecked'}
              <button
                type="button"
                class="btn btn-primary"
                data-testid="mark-read"
                disabled={saving.phase === 'saving' || savedNow}
                onclick={() => void markRead()}>{saving.phase === 'saving' ? 'Saving…' : savedNow ? 'Saved' : 'I’ve read it'}</button
              >
            {/if}
          </div>
          {#if saving.phase === 'saved' && savedNow}
            <p class="rv-msg" role="status" data-testid="review-msg">Saved: you read version {saving.v}.</p>
          {:else if saving.phase === 'stale'}
            <p class="rv-msg warn" role="alert" data-testid="review-msg">The page changed while you read it, so nothing was saved. It is reloaded: read the changes, then press I’ve read it again.</p>
          {:else if saving.phase === 'failed'}
            <p class="rv-msg warn" role="alert" data-testid="review-msg">Not saved: {saving.why}</p>
          {/if}
        </div>
      {:else}
        <p class="byline" data-testid="item-prov" data-prov={provenance.prov}>
          Written by {PROV[provenance.prov].word}{provenance.prov === 'flynn' ? '' : `, ${provenance.by}`} · version {article.current} · updated {when.format(new Date(updated))}
          {#if article.claims.length}· {article.claims.length} {article.claims.length === 1 ? 'claim' : 'claims'}{/if}
        </p>
      {/if}
    </header>

    <div class="tabs" role="navigation" aria-label="Parts of the article">
      <button type="button" class="on" onclick={() => root?.scrollIntoView({ behavior: 'smooth', block: 'start' })}>Read</button>
      {#if article.claims.length}<button type="button" onclick={() => go('a-claims')}>Claims <span class="c">{article.claims.length}</span></button>{/if}
      {#if article.files.length}<button type="button" onclick={() => go('a-files')}>Files <span class="c">{article.files.length}</span></button>{/if}
      <button type="button" onclick={() => go('a-versions')}>History <span class="c">{article.versions.length}</span></button>
      {#each tailSections as t (t.id)}<button type="button" onclick={() => go(t.id)}>{t.label}</button>{/each}
      {#if onedit}<button type="button" class="edit-tab" data-testid="article-edit-open" onclick={onedit}>Edit</button>{/if}
    </div>

    <div class="flow">
      <aside class="panel infobox" aria-label="At a glance" data-testid="infobox">
        <h2 class="ttl">{boxTitle}</h2>
        {#if pics.hero}
          <button type="button" class="hero" aria-label={`Open ${pics.hero.caption || pics.hero.name} larger`} onclick={() => (lightAt = 0)} data-testid="hero">
            <Picture hex={pics.hero.hex} alt={pics.hero.caption || pics.hero.name} width={1200} fit="contain" eager />
          </button>
          <p class="cap">{#if pics.hero.caption}{pics.hero.caption}{:else}<span class="mono">{pics.hero.name}</span>{/if}</p>
          {#if thumbs.length}
            <div class="thumbs">
              {#each thumbs as p, i (p.name)}
                <button type="button" aria-label={`Open ${p.caption || p.name}`} onclick={() => (lightAt = i + 1)}>
                  <Picture hex={p.hex} alt={p.caption || p.name} width={400} fit="cover" />
                </button>
              {/each}
              {#if moreThumbs}
                <button type="button" class="more" aria-label={`Open the other ${moreThumbs} pictures`} onclick={() => (lightAt = 1 + THUMBS)}>+{moreThumbs}</button>
              {/if}
            </div>
          {/if}
        {:else}
          <!-- no picture is attached: a plain tile says so, so the gap is visible (RL-16) -->
          <div class="nopic" data-testid="no-picture"><span class="glyph" aria-hidden="true">▣</span>No pictures attached</div>
        {/if}
        {#if canCover}
          <div class="change">
            <button type="button" class="btn btn-quiet" data-testid="change-picture" onclick={() => (choosingCover = true)}>{pics.hero ? 'Change picture' : 'Add a picture'}</button>
          </div>
        {/if}
        <table>
          <tbody>
            <tr class="grp"><td colspan="2">About</td></tr>
            <tr><th scope="row">Type</th><td>{article.type}</td></tr>
            {#if article.area}<tr><th scope="row">Area</th><td>{article.area}</td></tr>{/if}
            {#if article.applies.model}<tr><th scope="row">Model</th><td>{article.applies.model}</td></tr>{/if}
            {#if article.applies.hw_rev}<tr><th scope="row">Hardware rev</th><td>{article.applies.hw_rev}</td></tr>{/if}
            {#if article.applies.firmware}<tr><th scope="row">Firmware</th><td>{article.applies.firmware}</td></tr>{/if}
            {#if article.tags.length}<tr><th scope="row">Tags</th><td>{article.tags.join(', ')}</td></tr>{/if}
            {#if article.files.length || article.claims.length}
              <tr class="grp"><td colspan="2">On this page</td></tr>
              {#if pics.all.length}<tr><th scope="row">Pictures</th><td>{pics.all.length}</td></tr>{/if}
              {#if otherFiles.length}<tr><th scope="row">Files</th><td>{otherFiles.length}</td></tr>{/if}
              {#if article.claims.length}<tr><th scope="row">Claims</th><td>{article.claims.length}</td></tr>{/if}
            {/if}
            {#if shownLinks.length}
              <tr class="grp"><td colspan="2">In FlynnOS</td></tr>
              {#each shownLinks as l, i (i)}
                <tr>
                  <th scope="row">{l.says ?? l.ty}</th>
                  <td><a href={itemHref(l.id!)}>{l.id}</a>{#if l.title}&nbsp;<span class="dim">{l.title}</span>{/if}</td>
                </tr>
              {/each}
              {#if linked.length > shownLinks.length}
                <tr>
                  <td colspan="2" class="more-links"><button type="button" class="linkish" data-testid="more-links" onclick={() => go('h-links')}>{linked.length - shownLinks.length} more in Connected</button></td>
                </tr>
              {/if}
            {/if}
          </tbody>
        </table>
      </aside>

      {#if source.trim()}
        <div class="body" data-testid="article-body"><Markdown {source} anchor={ANCHOR} wide {pictures} /></div>
      {:else}
        <p class="quiet">This article has no body text.</p>
      {/if}

      {#if article.need.length}
        <section class="body" aria-labelledby="h-need">
          <h2 id="h-need">You will need</h2>
          <ul>{#each article.need as n, i (i)}<li>{n}</li>{/each}</ul>
        </section>
      {/if}

      {#if article.notes?.trim()}
        <section class="body" aria-labelledby="h-notes" data-testid="article-notes">
          <h2 id="h-notes">Notes</h2>
          <Markdown source={article.notes} wide />
        </section>
      {/if}

      {#if article.files.length}
        <section class="body" aria-labelledby="a-files" data-testid="attachments">
          <h2 id="a-files">{filesLabel}</h2>
          {#if otherFiles.length}
            <ul class="files">
              {#each otherFiles as f (f.name)}
                {@const hex = f.forgotten ? null : hexOf(f.blob)}
                <li class="panel file" data-file={f.name}>
                  {#if hex && isPdf(f) && !thumbGone[f.name]}
                    <button type="button" class="pg thumb" data-testid="pdf-thumb" aria-label={`Read ${f.name}`} onclick={() => openPdf(f)}>
                      {#key thumbTry[f.name] ?? 0}<img src={pageHref(hex, 1, 400)} alt="" loading="lazy" onerror={() => thumbFailed(f.name)} />{/key}
                    </button>
                  {:else if hex && isPdf(f)}
                    <button type="button" class="pg mono" aria-label={`Read ${f.name}`} onclick={() => openPdf(f)}>PDF</button>
                  {:else}
                    <span class="pg mono" aria-hidden="true">{(f.name.split('.').pop() ?? 'file').slice(0, 4).toUpperCase()}</span>
                  {/if}
                  <span class="fmeta">
                    {#if hex}
                      <a class="fname" href={originalHref(hex)} download={f.name}>{f.name}</a>
                    {:else}
                      <span class="fname">{f.name}</span>
                    {/if}
                    {#if f.forgotten}<span class="hint">{forgottenText(f.forgotten.at)}</span>{/if}
                    {#if f.caption}<span class="cap">{f.caption}</span>{/if}
                    {#if hex}
                      {@const kind = viewKind(f.mime, f.name, f.size)}
                      {#if kind === 'text' || kind === 'markdown'}
                        <!-- a new version of the same name is a new viewer: never the old words -->
                        {#key hex}<LooseView {hex} name={f.name} {kind} attached />{/key}
                      {/if}
                    {/if}
                    {#if hex && isPdf(f)}<button type="button" class="linkish read" data-testid="pdf-read" onclick={() => openPdf(f)}>Read it here</button>{/if}
                    <span class="hint">
                      {sizeText(f.size)} ·
                      {#if f.versions > 1}
                        <span class="ver" data-testid="file-versions" title="The same name again is a new version; this is the newest">{f.versions} versions</span>
                      {:else}1 version{/if}
                      · added {day.format(new Date(f.at))} by {f.by}
                    </span>
                    {#if pinnable && hex}<FileMore name={f.name} onforget={() => forgetting?.open(hex)} />{/if}
                    {#if f.older.length}
                      <details>
                        <summary>Older versions</summary>
                        <ul class="older">
                          {#each f.older as o, i (i)}
                            {@const was = o.forgotten ? null : hexOf(o.blob)}
                            <li>
                              {sizeText(o.size)}, added {day.format(new Date(o.at))} by {o.by}{#if o.forgotten}. {forgottenText(o.forgotten.at)}{/if}
                              {#if pinnable && was}<FileMore name={`${f.name}, ${sizeText(o.size)}, added ${day.format(new Date(o.at))}`} onforget={() => forgetting?.open(was)} />{/if}
                            </li>
                          {/each}
                        </ul>
                      </details>
                    {/if}
                  </span>
                </li>
              {/each}
            </ul>
          {/if}
          {#if pics.all.length}
            <p class="hint">
              {otherFiles.length ? 'Plus ' : ''}{pics.all.length} {pics.all.length === 1 ? 'picture' : 'pictures'}.
              <button type="button" class="linkish" onclick={() => (lightAt = 0)}>See {pics.all.length === 1 ? 'it' : 'them all'}</button>
            </p>
            {#if pinnable && storedPictures.length}
              <details data-testid="picture-files">
                <summary>Picture files</summary>
                <ul class="older">
                  {#each storedPictures as p, i (i)}
                    {@const hex = hexOf(p.v.blob)}
                    <li>
                      {p.name}, {sizeText(p.v.size)}, added {day.format(new Date(p.v.at))}
                      {#if hex}<FileMore name={`${p.name}, ${sizeText(p.v.size)}`} onforget={() => forgetting?.open(hex)} />{/if}
                    </li>
                  {/each}
                </ul>
              </details>
            {/if}
          {/if}
        </section>
      {/if}

      {#if pinnable}
        {#key id}<ForgetFile bind:this={forgetting} onchanged={() => onchanged?.()} />{/key}
      {/if}

      {#if article.claims.length}
        <section class="body" aria-labelledby="a-claims">
          <h2 id="a-claims">Claims</h2>
          <div class="chips" role="group" aria-label="Show claims">
            {#each chips as ch (ch.f)}
              {#if ch.n || ch.f === 'all'}
                <button type="button" class="fchip" data-f={ch.f} aria-pressed={filter === ch.f} onclick={() => (filter = ch.f)}>{ch.label} <span class="c">{ch.n}</span></button>
              {/if}
            {/each}
          </div>
          <ul class="claims">
            {#each article.claims as c, i (i)}
              {#if shows(c, i)}
                {@const others = differsWith[i] ?? []}
                {@const link = c.source ? sourceLink(c.source) : null}
                <li data-testid="claim" data-mark={c.mark ?? 'none'} class:dim={otherUnit(c)} class:differ={others.length > 0}>
                  <span class="marks">
                    {#if c.mark}
                      <span class="mark" data-mark={c.mark} title={MARK[c.mark].means} data-testid="claim-mark">{MARK[c.mark].word}</span>
                    {:else}
                      <span class="mark" data-mark="none" title="No mark was recorded" data-testid="claim-mark">Unmarked</span>
                    {/if}
                    {#if c.id}<span class="cid mono" title="Claim id" data-testid="claim-id">{c.id}</span>{/if}
                    {#if others.length}<span class="mark" data-mark="differ" data-testid="claim-differ" title="Another source gives a different value for this fact">Sources differ</span>{/if}
                  </span>
                  <span class="ctext">{c.text}{#if appliesText(c.applies)}<span class="ap mono"><span class="sr-only">Applies to&nbsp;</span>{appliesText(c.applies)}</span>{/if}</span>
                  {#if c.source}
                    <span class="hint src">Source:
                      {#if link}<a href={link.href} target="_blank" rel="noopener noreferrer">{link.text}</a>{#if link.rest}&nbsp;{link.rest}{/if}{:else}{c.source}{/if}
                    </span>
                  {/if}
                  {#if claimPdf[i]}
                    {@const cp = claimPdf[i]}
                    <button type="button" class="linkish src-open" data-testid="claim-pdf" onclick={() => cp && openPdf(cp.file, cp.page ?? 1, c.text)}
                      >Open {cp?.file.name}{cp?.page ? ` at page ${cp.page}` : ''}</button
                    >
                  {/if}
                  {#each others as o (o)}
                    <span class="hint vs">Differs from: “{article.claims[o]?.text}”</span>
                  {/each}
                  {#if c.at}<span class="hint">{day.format(new Date(c.at))}</span>{/if}
                </li>
              {/if}
            {/each}
          </ul>
        </section>
      {/if}

      <ArticleHistory {id} {v} {title} {article} {onchanged} />

      {#if tail}<div class="tail body">{@render tail()}</div>{/if}
    </div>
  </div>
</div>

<Lightbox pics={pics.all} bind:at={lightAt} oncover={canCover ? useAsCover : undefined} />
<PdfViewer bind:file={pdfOpen} bind:page={pdfPage} why={pdfWhy} />

<!-- the phone bar (C8): contents, claims, files and the camera, in thumb reach -->
<nav class="phonebar" aria-label="Article" data-testid="phone-bar">
  {#if barMenu}
    <ol class="panel barmenu" data-testid="phone-contents">
      {#each sections as s (s.id)}
        <li><button type="button" onclick={() => { barMenu = false; go(s.id); }}>{s.label}</button></li>
      {/each}
    </ol>
  {/if}
  <button type="button" aria-expanded={barMenu} onclick={() => (barMenu = !barMenu)}>Contents</button>
  {#if article.claims.length}<button type="button" onclick={() => { barMenu = false; go('a-claims'); }}>Claims</button>{/if}
  {#if article.files.length}<button type="button" onclick={() => { barMenu = false; go('a-files'); }}>Files</button>{/if}
  {#if version}
    <button type="button" class="cam" data-testid="phone-camera" onclick={() => { barMenu = false; camera?.click(); }}>Photo</button>
    <input
      bind:this={camera}
      class="sr-only"
      type="file"
      accept="image/*"
      capture="environment"
      tabindex="-1"
      aria-hidden="true"
      data-testid="phone-camera-input"
      onchange={(e) => {
        const input = e.currentTarget as HTMLInputElement;
        photo = input.files?.[0] ?? null;
        input.value = '';
      }}
    />
  {/if}
</nav>
{#if canCover}
  {#key id}<CoverSheet bind:open={choosingCover} {id} {version} files={article.files} pics={pics.all} cover={article.cover ?? null} onchanged={() => onchanged?.()} />{/key}
{/if}
{#if version}
  <PhotoSheet {id} {version} body={article.body ?? ''} bind:file={photo} onadded={onreviewed} />
{/if}

<style>
  .art {
    display: grid;
    grid-template-columns: 12.5rem minmax(0, 1fr);
    gap: 1.75rem;
    max-width: 1240px;
    min-width: 0;
  }

  .panel {
    background: var(--ink-2);
    border: 1px solid var(--line);
    border-radius: var(--radius);
  }

  .h-sec {
    margin: 0 0 var(--sp-2);
    color: var(--text-faint);
    font-size: var(--fs-xs);
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
  }

  /* the rail: sticks while the page scrolls */
  .rail {
    position: sticky;
    top: 0;
    align-self: start;
    max-height: 100dvh;
    overflow-y: auto;
    font-size: var(--fs-s);
  }

  .toc,
  .box {
    padding: var(--sp-3);
  }

  .box {
    margin-top: var(--sp-3);
  }

  .toc ol {
    margin: 0;
    padding-left: 1.1rem;
    color: var(--text-dim);
  }

  .toc li {
    margin: 0.18rem 0;
  }

  .toc a {
    color: var(--text-dim);
  }

  .toc li.on > a {
    color: var(--live);
    font-weight: 600;
  }

  .tally {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: var(--sp-1) var(--sp-2);
    align-items: center;
  }

  .tally .n {
    font-family: var(--font-mono);
    font-weight: 600;
    text-align: right;
  }

  .setup label {
    display: flex;
    flex-direction: column;
    gap: 2px;
    margin-bottom: var(--sp-2);
  }

  .setup select {
    min-height: 32px;
    padding: 0.3rem 0.4rem;
    border: 1px solid var(--line-strong);
    border-radius: 7px;
    background: var(--ink-3);
    color: var(--text);
    font: inherit;
  }

  .setup .hint {
    margin: 0;
  }

  .main {
    min-width: 0;
  }

  .ids {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  .idn {
    color: var(--live);
  }

  .chip {
    display: inline-flex;
    align-items: center;
    padding: 0.12rem 0.55rem;
    border: 1px solid var(--line-strong);
    border-radius: 999px;
    color: var(--text-dim);
    font-size: var(--fs-xs);
    white-space: nowrap;
  }

  .chip.dash {
    border-style: dashed;
  }

  .pin {
    color: var(--live);
    border-color: var(--live);
  }

  h1 {
    margin: var(--sp-2) 0 var(--sp-1);
    font-size: 1.75rem;
    line-height: 1.2;
    letter-spacing: -0.01em;
  }

  .why {
    max-width: 62rem;
    margin: 0 0 var(--sp-2);
    color: var(--text-dim);
  }

  .byline {
    margin: 0;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .edit-tab {
    margin-left: auto;
  }

  .cid {
    color: var(--text-faint);
    font-size: var(--fs-xs);
  }

  /* the review bar (Codex C5): amber while someone else's writing waits for
     Flynn's read, quiet once he has read this version */
  .review {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2) var(--sp-4);
    margin-top: var(--sp-3);
    padding: var(--sp-3) var(--sp-4);
    border: 1px solid var(--needs);
    border-radius: var(--radius);
    background: var(--needs-soft);
  }

  .review.checked {
    border-color: var(--line);
    background: var(--ink-2);
  }

  .rv-line {
    flex: 1 1 24rem;
    margin: 0;
    font-size: var(--fs-s);
    line-height: 1.5;
  }

  .rv-line .byline {
    display: block;
  }

  .rv-state strong {
    color: var(--needs);
  }

  .rv-claims {
    color: var(--text-dim);
  }

  .rv-do {
    display: flex;
    gap: var(--sp-2);
  }

  .rv-msg {
    flex-basis: 100%;
    margin: 0;
    font-size: var(--fs-s);
  }

  .rv-msg.warn {
    color: var(--needs);
  }

  .tabs {
    display: flex;
    gap: 0.2rem;
    margin: var(--sp-4) 0 var(--sp-4);
    border-bottom: 1px solid var(--line);
    overflow-x: auto;
    overflow-y: hidden;
    scrollbar-width: none;
  }

  .tabs button {
    min-height: 40px;
    margin-bottom: -1px;
    padding: var(--sp-2) 0.85rem;
    border: 0;
    border-bottom: 2px solid transparent;
    background: none;
    color: var(--text-dim);
    font: inherit;
    font-size: var(--fs-s);
    white-space: nowrap;
    cursor: pointer;
  }

  .tabs button.on {
    color: var(--text);
    border-bottom-color: var(--live);
  }

  .tabs .c {
    margin-left: 0.25rem;
    color: var(--text-faint);
    font-size: var(--fs-xs);
  }

  /* the text flows around the infobox, as on Wikipedia */
  .flow {
    display: flow-root;
  }

  .infobox {
    float: right;
    width: 22rem;
    margin: 0 0 var(--sp-4) var(--sp-5);
    overflow: hidden;
  }

  .infobox .ttl {
    margin: 0;
    padding: var(--sp-3) var(--sp-4);
    border-bottom: 1px solid var(--line);
    background: var(--ink-3);
    font-size: var(--fs-m);
    text-align: center;
  }

  .hero {
    display: block;
    width: 100%;
    aspect-ratio: 3 / 2;
    padding: 0;
    border: 0;
    background: #fff;
    cursor: zoom-in;
  }

  .cap {
    margin: 0;
    padding: var(--sp-2) var(--sp-3);
    border-bottom: 1px solid var(--line);
    color: var(--text-dim);
    font-size: var(--fs-xs);
    overflow-wrap: anywhere;
  }

  .thumbs {
    display: grid;
    grid-template-columns: repeat(4, 1fr);
    gap: 0.35rem;
    padding: var(--sp-2) var(--sp-3);
    border-bottom: 1px solid var(--line);
  }

  .thumbs button {
    aspect-ratio: 1;
    padding: 0;
    overflow: hidden;
    border: 1px solid var(--line);
    border-radius: 6px;
    background: #fff;
    cursor: zoom-in;
  }

  .thumbs button.more {
    background: var(--ink-3);
    color: var(--text-dim);
    font: inherit;
    font-size: var(--fs-xs);
  }

  .hero:focus-visible,
  .thumbs button:focus-visible {
    outline: 2px solid var(--live);
    outline-offset: -2px;
  }

  .change {
    display: grid;
    padding: var(--sp-2) var(--sp-3);
    border-bottom: 1px solid var(--line);
  }

  .change button {
    min-height: 44px;
  }

  .nopic {
    display: grid;
    place-items: center;
    gap: var(--sp-1);
    aspect-ratio: 3 / 2;
    border-bottom: 1px solid var(--line);
    background: var(--ink-3);
    color: var(--text-faint);
    font-size: var(--fs-s);
    align-content: center;
  }

  .glyph {
    font-size: 2rem;
    line-height: 1;
  }

  .infobox table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--fs-s);
  }

  .infobox th {
    width: 38%;
    padding: 0.38rem 0.5rem 0.38rem 0.95rem;
    color: var(--text-dim);
    font-weight: 500;
    text-align: left;
    vertical-align: top;
  }

  .infobox td {
    padding: 0.38rem 0.95rem 0.38rem 0.3rem;
    vertical-align: top;
    overflow-wrap: anywhere;
  }

  .infobox tr + tr th,
  .infobox tr + tr td {
    border-top: 1px solid var(--line);
  }

  .infobox .grp td {
    padding: 0.3rem 0.95rem;
    background: var(--ink-3);
    color: var(--text-faint);
    font-size: var(--fs-xs);
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
  }

  .more-links {
    color: var(--text-dim);
    font-size: var(--fs-xs);
  }

  .dim {
    color: var(--text-dim);
  }

  /* the body: a comfortable measure, headings ruled like Wikipedia's */
  .body {
    font-size: var(--fs-m);
    line-height: 1.6;
    overflow-wrap: anywhere;
  }

  .body :global(h2),
  .body > h2 {
    margin: 1.8rem 0 0.6rem;
    padding-bottom: 0.3rem;
    border-bottom: 1px solid var(--line);
    font-size: 1.3rem;
    scroll-margin-top: var(--sp-4);
  }

  .body :global(h3) {
    margin: 1.3rem 0 0.45rem;
    font-size: 1.05rem;
    scroll-margin-top: var(--sp-4);
  }

  .body :global(p),
  .body :global(li) {
    max-width: 46rem;
  }

  .body :global(p),
  .body :global(ul),
  .body :global(ol) {
    margin: 0 0 var(--sp-3);
  }

  .body :global(ul),
  .body :global(ol) {
    padding-left: var(--sp-5);
  }

  .quiet,
  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .files {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(14rem, 1fr));
    gap: var(--sp-3);
    max-width: 46rem;
    margin: 0 0 var(--sp-3);
    padding: 0;
    list-style: none;
  }

  /* the text's list indent (.body ul) would else beat the `padding: 0` above */
  .body .files {
    padding-left: 0;
  }

  .file {
    display: grid;
    grid-template-columns: 3rem minmax(0, 1fr);
    gap: var(--sp-3);
    padding: var(--sp-2) var(--sp-3);
    max-width: none;
    min-width: 0;
  }

  /* an opened file takes the whole row, not one narrow card of it */
  .file:has(:global([data-testid='loose-view'])) {
    grid-column: 1 / -1;
  }

  /* the phone bar: only on a phone-sized screen, fixed at the bottom */
  .phonebar {
    display: none;
  }

  @media (max-width: 759.98px) {
    .phonebar {
      position: fixed;
      z-index: 15;
      left: 0;
      right: 0;
      bottom: 0;
      display: flex;
      gap: var(--sp-1);
      padding: var(--sp-1) var(--sp-2) calc(var(--safe-b) + var(--sp-1));
      border-top: 1px solid var(--line-strong);
      background: var(--glass-solid);
    }

    .phonebar > button {
      flex: 1;
      min-height: 44px;
      border: 0;
      border-radius: var(--radius-s);
      background: none;
      color: var(--text);
      font: inherit;
      font-size: var(--fs-s);
    }

    .phonebar > button[aria-expanded='true'] {
      background: var(--ink-3, var(--ink-2));
    }

    .phonebar > .cam {
      background: var(--live);
      color: var(--ink);
      font-weight: 600;
    }

    .barmenu {
      position: absolute;
      left: var(--sp-2);
      right: var(--sp-2);
      bottom: calc(100% + var(--sp-1));
      max-height: 60dvh;
      overflow: auto;
      margin: 0;
      padding: var(--sp-1);
      list-style: none;
    }

    .barmenu button {
      width: 100%;
      min-height: 44px;
      padding: 0 var(--sp-3);
      border: 0;
      background: none;
      color: var(--text);
      font: inherit;
      text-align: left;
    }

    /* the last lines of the article stay above the bar */
    .art {
      padding-bottom: calc(var(--safe-b) + 4rem);
    }
  }

  button.pg {
    padding: 0;
    color: var(--text-dim);
    font: inherit;
    font-size: var(--fs-xs);
    cursor: zoom-in;
  }

  .pg.thumb {
    overflow: hidden;
    background: #fff;
  }

  .pg.thumb img {
    display: block;
    width: 100%;
    height: 100%;
    object-fit: cover;
    object-position: top;
  }

  .read {
    align-self: flex-start;
    font-size: var(--fs-s);
  }

  .src-open {
    align-self: flex-start;
    font-size: var(--fs-xs);
  }

  .pg {
    display: grid;
    place-items: center;
    width: 3rem;
    aspect-ratio: 0.707;
    border: 1px solid var(--line);
    border-radius: 4px;
    background: var(--ink-3);
    color: var(--text-faint);
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    font-weight: 600;
  }

  .fmeta {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .fname {
    font-family: var(--font-mono);
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }

  .fmeta .cap {
    padding: 0;
    border: 0;
  }

  .ver {
    color: var(--live);
  }

  .older {
    margin: var(--sp-1) 0 0;
    padding: 0;
    list-style: none;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  summary {
    min-height: 24px;
    color: var(--text-dim);
    font-size: var(--fs-s);
    cursor: pointer;
  }

  .linkish {
    padding: 0;
    border: 0;
    background: none;
    color: var(--live);
    font: inherit;
    cursor: pointer;
  }

  .claims {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    max-width: 52rem;
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .claims li {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--sp-1) var(--sp-3);
    max-width: none;
    padding: var(--sp-2) var(--sp-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
    background: var(--ink-2);
  }

  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
    margin: 0 0 var(--sp-3);
  }

  .fchip {
    min-height: 32px;
    padding: 0.15rem 0.7rem;
    border: 1px solid var(--line-strong);
    border-radius: 999px;
    background: none;
    color: var(--text-dim);
    font: inherit;
    font-size: var(--fs-xs);
    cursor: pointer;
  }

  .fchip[aria-pressed='true'] {
    border-color: var(--live);
    background: var(--live-soft);
    color: var(--live);
  }

  .fchip[data-f='differ'] {
    border-color: var(--needs);
    color: var(--needs);
  }

  .fchip .c {
    color: inherit;
    opacity: 0.8;
  }

  .marks {
    display: inline-flex;
    flex-wrap: wrap;
    gap: var(--sp-1);
    order: 0;
  }

  .claims li.differ {
    border-color: rgb(255 181 71 / 0.45);
    background: rgb(255 181 71 / 0.05);
  }

  .ap {
    margin-left: var(--sp-2);
    padding: 0 0.3rem;
    border: 1px solid var(--line);
    border-radius: 5px;
    color: var(--text-dim);
    font-size: var(--fs-xs);
  }

  .src a {
    overflow-wrap: anywhere;
  }

  .claims li.dim {
    opacity: 0.45;
  }

  .ctext {
    flex: 1 1 100%;
    order: 1;
  }


  .claims .hint {
    order: 2;
  }

  /* the mark is always a word; colour only backs it up (the brief: source grey, Flynn saw green, tested cyan, disputed amber) */
  .mark {
    padding: 1px var(--sp-2);
    border: 1px solid var(--line-strong);
    border-radius: 5px;
    color: var(--text-dim);
    font-size: var(--fs-xs);
    font-weight: 600;
    white-space: nowrap;
  }

  /* the glyph is drawn by CSS, so the words stay the label (colour, glyph and word: never colour alone) */
  .mark::before {
    margin-right: 0.25rem;
  }

  .mark[data-mark='source-says']::before {
    content: '▤';
  }

  .mark[data-mark='flynn-saw']::before {
    content: '◉';
  }

  .mark[data-mark='tested']::before {
    content: '✓';
  }

  .mark[data-mark='disputed']::before {
    content: '⚠';
  }

  .mark[data-mark='differ']::before {
    content: '≠';
  }

  .mark[data-mark='source-says'] {
    color: #b7c0cf;
    border-color: rgb(154 164 181 / 0.35);
    background: rgb(154 164 181 / 0.14);
  }

  .mark[data-mark='flynn-saw'] {
    color: var(--up);
    border-color: var(--up);
    background: var(--up-soft);
  }

  .mark[data-mark='differ'] {
    color: var(--needs);
    border: 1px dashed var(--needs);
  }

  .mark[data-mark='tested'] {
    color: var(--live);
    border-color: var(--live);
    background: var(--live-soft);
  }

  .mark[data-mark='disputed'] {
    color: var(--needs);
    border-color: var(--needs);
    background: var(--needs-soft);
  }

  .mono {
    font-family: var(--font-mono);
  }

  .tail {
    clear: both;
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
  }

  /* a middling box: the infobox narrows */
  @container (max-width: 1100px) {
    .infobox {
      width: 18rem;
    }
  }

  /* a split pane, a tablet: the rail drops */
  @container (max-width: 859.98px) {
    .art {
      grid-template-columns: minmax(0, 1fr);
    }

    .rail {
      display: none;
    }
  }

  /* a phone: the infobox sits above the text, full width */
  @container (max-width: 640px) {
    h1 {
      font-size: 1.32rem;
    }

    .why {
      font-size: var(--fs-s);
    }

    .infobox {
      float: none;
      width: auto;
      margin: 0 0 var(--sp-4);
    }
  }
</style>
