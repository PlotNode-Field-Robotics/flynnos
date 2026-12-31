<script lang="ts">
  // Bench guides (FT-1038): pick an instrument, pick a test, then one step at a
  // time with the key, jack or port lit on a picture of the panel. Explore mode
  // names whatever is tapped. The steps are data (web/src/guides/<id>.json and
  // lib/guides.ts); nothing here talks to the server. Where a live reading
  // will go is `liveFor` in lib/guides.ts (null until SAW reaches the Portal).
  import { untrack } from 'svelte';
  import {
    GUIDES,
    boldRuns,
    frame,
    guideOf,
    liveFor,
    pictureUrl,
    stepsOf,
    summaryOf,
    verdict,
    type Guide,
    type GuideTest,
  } from '../lib/guides';
  import { itemHref, navigateHref, openItem, route } from '../lib/router.svelte';

  const query = $derived(new URLSearchParams(route.search));
  const guide = $derived(guideOf(query.get('g')));

  interface Kept {
    test: string;
    step: number;
    mode: 'steps' | 'explore';
    zoom: 'close' | 'whole' | null;
    side: string;
    vals: Record<string, string>;
  }

  const keyOf = (g: Guide) => `flynnos.guide.${g.id}`;

  function load(g: Guide, wantTest: string | null): Kept {
    let saved: Partial<Kept> = {};
    try {
      const raw = JSON.parse(localStorage.getItem(keyOf(g)) ?? 'null') as unknown;
      if (raw && typeof raw === 'object') saved = raw as Partial<Kept>;
    } catch {
      // storage is off or the saved value is junk: start fresh
    }
    const has = (id: unknown) => g.tests.some((t) => t.id === id);
    const test = has(wantTest) ? wantTest! : has(saved.test) ? saved.test! : (g.tests[0]?.id ?? '');
    const t = g.tests.find((x) => x.id === test);
    const keepStep = t !== undefined && test === saved.test && Number.isInteger(saved.step) && saved.step! >= 0 && saved.step! < stepsOf(g, t).length;
    const vals: Record<string, string> = {};
    if (saved.vals && typeof saved.vals === 'object') {
      for (const [k, v] of Object.entries(saved.vals)) if (typeof v === 'string' && v.length <= 32) vals[k] = v;
    }
    return {
      test,
      step: keepStep ? saved.step! : 0,
      mode: saved.mode === 'explore' ? 'explore' : 'steps',
      zoom: saved.zoom === 'close' || saved.zoom === 'whole' ? saved.zoom : null,
      side: typeof saved.side === 'string' && saved.side in g.sides ? saved.side : (Object.keys(g.sides)[0] ?? ''),
      vals,
    };
  }

  let s = $state<Kept>({ test: '', step: 0, mode: 'steps', zoom: null, side: 'front', vals: {} });
  let pick = $state<string | null>(null);
  let copied = $state<string | null>(null);

  // a different guide (or a test named in the address): read what this device kept
  $effect(() => {
    const g = guide;
    const want = query.get('t');
    if (!g) return;
    untrack(() => {
      if (s.test && g.tests.some((t) => t.id === s.test) && (want === null || want === s.test)) return;
      s = load(g, want);
      pick = null;
    });
  });

  $effect(() => {
    const g = guide;
    const snap = JSON.stringify(s);
    if (!g || !s.test) return;
    try {
      localStorage.setItem(keyOf(g), snap);
    } catch {
      // storage is off: the place is kept for this page only
    }
  });

  const test = $derived<GuideTest | undefined>(guide?.tests.find((t) => t.id === s.test));
  const steps = $derived(guide && test ? stepsOf(guide, test) : []);
  const step = $derived(steps[Math.min(s.step, Math.max(0, steps.length - 1))]);
  const side = $derived(s.mode === 'explore' ? s.side : (step?.side ?? s.side));
  const sideDef = $derived(guide?.sides[side]);
  const spotsHere = $derived(guide ? Object.entries(guide.spots).filter(([, sp]) => sp.side === side) : []);
  const lit = $derived(s.mode === 'steps' && step ? step.spots : []);

  let frameW = $state(0);
  let narrow = $state(false);
  $effect(() => {
    const mq = matchMedia('(max-width: 699px)');
    narrow = mq.matches;
    const on = () => (narrow = mq.matches);
    mq.addEventListener('change', on);
    return () => mq.removeEventListener('change', on);
  });
  const close = $derived((s.zoom ?? (narrow ? 'close' : 'whole')) === 'close');
  const focusSpots = $derived.by(() => {
    if (!guide) return [];
    const ids = s.mode === 'steps' ? lit : pick ? [pick] : [];
    return ids.flatMap((id) => {
      const sp = guide.spots[id];
      return sp && sp.side === side ? [sp] : [];
    });
  });
  const fr = $derived(sideDef && frameW > 0 ? frame(sideDef.aspect, frameW, focusSpots, close) : null);
  const screenSpot = $derived(guide?.screen_spot ? guide.spots[guide.screen_spot] : undefined);
  const picked = $derived(pick && guide ? guide.spots[pick] : undefined);
  const live = $derived(guide ? liveFor(guide) : null);

  // the picture slides to the next spot only after the first draw
  let ready = $state(false);
  $effect(() => {
    if (!fr || ready) return;
    const id = requestAnimationFrame(() => requestAnimationFrame(() => (ready = true)));
    return () => cancelAnimationFrame(id);
  });

  function chooseTest(id: string) {
    s.test = id;
    s.step = 0;
    s.mode = 'steps';
    pick = null;
    copied = null;
    if (guide) history.replaceState(history.state, '', `/guides?g=${guide.id}&t=${id}`);
  }

  let stage = $state<HTMLDivElement>();
  function go(d: number) {
    s.step = Math.max(0, Math.min(steps.length - 1, s.step + d));
    pick = null;
    copied = null;
    if (narrow) stage?.scrollIntoView({ block: 'nearest' });
  }

  function next() {
    if (s.step === steps.length - 1) {
      s.step = 0;
      pick = null;
      copied = null;
    } else go(1);
  }

  function setMode(m: 'steps' | 'explore') {
    if (m === 'explore') s.side = step?.side ?? s.side;
    s.mode = m;
    pick = null;
  }

  function tapSpot(id: string) {
    pick = pick === id ? null : id;
  }

  function onKey(e: KeyboardEvent) {
    if (!guide || s.mode !== 'steps' || e.metaKey || e.ctrlKey || e.altKey) return;
    const t = e.target as HTMLElement | null;
    if (t && (t.closest('input, textarea, select, [contenteditable], dialog') || t.isContentEditable)) return;
    if (e.key === 'ArrowRight') go(1);
    else if (e.key === 'ArrowLeft') go(-1);
  }

  const summary = $derived(guide ? summaryOf(guide, s.vals) : '');
  async function copy() {
    try {
      await navigator.clipboard.writeText(summary);
      copied = 'Copied';
    } catch {
      copied = 'Select the text above and copy it';
    }
  }

  function open(e: MouseEvent, id: string) {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    navigateHref(`/guides?g=${id}`, 'guides');
  }
</script>

<svelte:window onkeydown={onKey} />

{#snippet rich(text: string)}{#each boldRuns(text) as r, i (i)}{#if r.bold}<strong>{r.text}</strong>{:else}{r.text}{/if}{/each}{/snippet}

<div class="page">
  {#if !guide}
    <h1>Guides</h1>
    <p class="hint">Step-by-step setups for the bench instruments: which key to press and which jack to use, shown on the instrument itself.</p>
    {#if query.get('g')}<p class="problem" role="alert">No guide by that name. Pick one below.</p>{/if}
    <ul class="list" data-testid="guides">
      {#each GUIDES as g (g.id)}
        <li>
          <a class="tile" href={`/guides?g=${g.id}`} onclick={(e) => open(e, g.id)} data-guide={g.id}>
            <img src={pictureUrl(Object.values(g.sides)[0]?.image ?? '')} alt="" />
            <span class="name">{g.instrument}</span>
            <span class="hint">{g.tests.length} {g.tests.length === 1 ? 'test' : 'tests'}: {g.tests.map((t) => t.name).join(', ')}</span>
          </a>
        </li>
      {/each}
    </ul>
  {:else if test && step && sideDef}
    <header class="head">
      <h1>{guide.name}</h1>
      <p class="hint intro">
        {guide.intro}
        {#if guide.codex}<a href={itemHref(guide.codex)} onclick={(e) => openItem(e, guide.codex!)}>Codex page {guide.codex}</a>{/if}
      </p>
    </header>

    <div class="tests" role="group" aria-label="Choose a test" data-testid="tests">
      {#each guide.tests as t (t.id)}
        <button type="button" aria-pressed={t.id === s.test} data-test={t.id} onclick={() => chooseTest(t.id)}>
          {t.name}<span class="tag">{t.tag}</span>
        </button>
      {/each}
    </div>

    <div class="bar">
      <div class="seg" role="group" aria-label="Mode">
        <button type="button" aria-pressed={s.mode === 'steps'} onclick={() => setMode('steps')}>Steps</button>
        <button type="button" aria-pressed={s.mode === 'explore'} onclick={() => setMode('explore')}>Explore</button>
      </div>
      <div class="seg" role="group" aria-label="Zoom">
        <button type="button" aria-pressed={close} onclick={() => (s.zoom = 'close')}>Close-up</button>
        <button type="button" aria-pressed={!close} onclick={() => (s.zoom = 'whole')}>Whole panel</button>
      </div>
      {#if s.mode === 'explore' && Object.keys(guide.sides).length > 1}
        <div class="seg" role="group" aria-label="Side">
          {#each Object.entries(guide.sides) as [id, sd] (id)}
            <button
              type="button"
              aria-pressed={s.side === id}
              onclick={() => {
                s.side = id;
                pick = null;
              }}>{sd.label}</button
            >
          {/each}
        </div>
      {/if}
    </div>

    <div class="main">
      <section class="picture">
        <div
          class="stage"
          class:explore={s.mode === 'explore'}
          bind:this={stage}
          bind:clientWidth={frameW}
          style:height={fr ? `${fr.height}px` : undefined}
          data-testid="stage"
          data-side={side}
        >
          <div
            class="inner"
            class:anim={ready}
            style:width={fr ? `${fr.width}px` : '100%'}
            style:transform={fr ? `translate(${fr.x}px, ${fr.y}px)` : undefined}
          >
            <img src={pictureUrl(sideDef.image)} alt={sideDef.alt} draggable="false" />
            {#each spotsHere as [id, sp] (id)}
              <button
                type="button"
                class="spot"
                class:round={sp.round}
                class:on={lit.includes(id)}
                class:picked={pick === id}
                aria-label={sp.name}
                aria-pressed={pick === id}
                data-spot={id}
                style:left={`${sp.box[0]}%`}
                style:top={`${sp.box[1]}%`}
                style:width={`${sp.box[2]}%`}
                style:height={`${sp.box[3]}%`}
                onclick={() => tapSpot(id)}
              ></button>
            {/each}
            {#if s.mode === 'steps' && step.screen && screenSpot && screenSpot.side === side}
              <div
                class="lcd"
                aria-hidden="true"
                data-testid="lcd"
                style:left={`${screenSpot.box[0] + 0.3}%`}
                style:top={`${screenSpot.box[1] + 0.6}%`}
                style:width={`${screenSpot.box[2] - 0.6}%`}
                style:height={`${screenSpot.box[3] - 1.2}%`}
              >
                <div class="top">● Trigger</div>
                <div class="read"><div class="r">{step.screen.reading}</div><div class="u">{step.screen.unit}</div></div>
                <div class="bot">{#if step.screen.range}Range <span>{step.screen.range}</span>{:else}&nbsp;{/if}</div>
                <div class="sk">sketch</div>
              </div>
            {/if}
          </div>
        </div>
        <div class="under"><span>{sideDef.caption}</span><span>Tap any part to see what it is.</span></div>
      </section>

      <section class="card" aria-live="polite" data-testid="card">
        {#if s.mode === 'explore'}
          <p class="big">Explore the {guide.short}</p>
          <p class="why">Tap any part of the picture to see its name and what it does.{#if Object.keys(guide.sides).length > 1} Switch sides above.{/if}</p>
        {:else}
          <div class="count"><span>{test.name}</span><span data-testid="stepno">Step {s.step + 1} of {steps.length}</span></div>
          <div class="dots" aria-hidden="true">
            {#each Array.from(steps.keys()) as i (i)}<i class:done={i < s.step} class:cur={i === s.step}></i>{/each}
          </div>
          {#if s.step === 0}<p class="safety"><strong>Safety.</strong> {@render rich(test.safety)}</p>{/if}
          <p class="big" data-testid="steptext">{step.text}</p>
          <p class="why">{@render rich(step.why)}</p>
          {#if live}
            <p class="live" data-testid="live">Live from SAW: <strong>{live.value} {live.unit}</strong></p>
          {/if}
          {#if step.check}
            {@const c = step.check}
            {@const v = verdict(c, s.vals[c.id])}
            <div class="expect">
              <label for={`chk-${c.id}`}>{c.label}</label>
              <input
                id={`chk-${c.id}`}
                type="text"
                inputmode="decimal"
                autocomplete="off"
                maxlength="32"
                placeholder={`e.g. ${c.lo < 1.5 ? '1.0003' : '10.002'}`}
                value={s.vals[c.id] ?? ''}
                oninput={(e) => (s.vals[c.id] = e.currentTarget.value)}
              />
              {#if v}<p class="verdict {v.kind}" data-testid="verdict">{v.text}</p>{/if}
            </div>
          {/if}
          {#if step.final && summary}
            <pre data-testid="summary">{summary}</pre>
            <button type="button" class="btn copy" onclick={copy}>{copied ?? 'Copy this line'}</button>
          {/if}
          <div class="nav">
            <button type="button" class="btn" disabled={s.step === 0} onclick={() => go(-1)}>Back</button>
            <button type="button" class="btn next" onclick={next}>{s.step === steps.length - 1 ? 'Start over' : 'Next'}</button>
          </div>
        {/if}
        {#if picked}
          <div class="info" data-testid="info">
            <h2>{picked.name}</h2>
            <p>{picked.what}</p>
            <p class="src">From: {picked.source}</p>
          </div>
        {/if}
      </section>
    </div>

    {#if s.mode === 'explore' || s.step > 0}
      <p class="safety"><strong>Safety.</strong> {@render rich(test.safety)}</p>
    {/if}

    <footer class="sources">
      <h2>Where this comes from</h2>
      <ul>
        {#each guide.sources as line, i (i)}<li>{line}</li>{/each}
      </ul>
    </footer>
  {/if}
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    max-width: 1240px;
    --spot: #e5007d;
    --spot-soft: rgba(229, 0, 125, 0.25);
  }

  h1 {
    margin: 0;
  }

  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
    margin: 0;
  }

  .problem {
    color: var(--needs);
    margin: 0;
  }

  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 320px), 1fr));
    gap: var(--sp-3);
  }

  .tile {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-3);
    border-radius: var(--radius);
    border: 1px solid var(--line);
    background: var(--ink-2);
    color: var(--text);
    text-decoration: none;
  }

  .tile:hover {
    border-color: var(--line-strong);
  }

  .tile img {
    width: 100%;
    height: auto;
    border-radius: var(--radius-s);
    background: #fff;
  }

  .tile .name {
    font-weight: 650;
  }

  .head {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .intro a {
    margin-left: var(--sp-1);
    color: var(--live);
  }

  .tests {
    display: flex;
    gap: var(--sp-2);
    /* every test in view: a sideways row hid some with no hint */
    flex-wrap: wrap;
  }

  .tests button,
  .seg button {
    font: inherit;
    font-weight: 600;
    min-height: 44px;
    padding: var(--sp-2) var(--sp-3);
    color: var(--text);
    cursor: pointer;
    flex: none;
  }

  .tests button {
    border-radius: var(--radius-s);
    border: 1px solid var(--line);
    background: var(--ink-2);
    text-align: left;
  }

  .tests button[aria-pressed='true'] {
    background: var(--live-soft);
    border-color: var(--live);
    color: var(--live);
  }

  .tests .tag {
    display: block;
    font-weight: 500;
    font-size: var(--fs-xs);
    color: var(--text-dim);
  }

  .bar {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .seg {
    display: flex;
    gap: var(--sp-1);
    padding: 3px;
    border-radius: var(--radius-s);
    background: var(--ink-2);
    border: 1px solid var(--line);
  }

  .seg button {
    min-height: 38px;
    border: 0;
    border-radius: calc(var(--radius-s) - 3px);
    background: transparent;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .seg button[aria-pressed='true'] {
    background: var(--live-soft);
    color: var(--live);
  }

  .main {
    display: grid;
    gap: var(--sp-3);
    grid-template-columns: minmax(0, 1fr);
  }

  @media (min-width: 1100px) {
    .main {
      grid-template-columns: minmax(0, 1.7fr) minmax(0, 1fr);
      align-items: start;
    }
  }

  .stage {
    position: relative;
    overflow: hidden;
    border-radius: var(--radius);
    background: #fff;
    border: 1px solid var(--line);
    touch-action: pan-y;
    min-height: 120px;
  }

  .inner {
    position: absolute;
    left: 0;
    top: 0;
    container-type: inline-size;
  }

  .inner.anim {
    transition:
      transform 0.45s ease,
      width 0.45s ease;
  }

  .inner img {
    display: block;
    width: 100%;
    height: auto;
    user-select: none;
  }

  .spot {
    position: absolute;
    border: 0;
    padding: 0;
    margin: 0;
    background: transparent;
    border-radius: 8px;
    cursor: pointer;
  }

  .spot.round {
    border-radius: 50%;
  }

  .explore .spot {
    outline: 2px solid rgba(229, 0, 125, 0.6);
    outline-offset: 1px;
  }

  .spot.on {
    outline: 4px solid var(--spot);
    outline-offset: 2px;
    box-shadow: 0 0 0 7px var(--spot-soft);
    animation: pulse 1.3s ease-in-out infinite;
  }

  .spot.picked {
    outline: 4px solid #3f6fb8;
    outline-offset: 2px;
    box-shadow: 0 0 0 7px rgba(63, 111, 184, 0.3);
  }

  @keyframes pulse {
    50% {
      box-shadow: 0 0 0 14px rgba(229, 0, 125, 0);
      outline-offset: 5px;
    }
  }

  /* the screen sketch: sized in container units so it scales with the picture */
  .lcd {
    position: absolute;
    background: #0b0d10;
    display: grid;
    grid-template-rows: auto 1fr auto;
    pointer-events: none;
    border: 2px solid var(--spot);
  }

  .lcd .top {
    background: #3b4b5c;
    color: #3ad66b;
    font-size: 2.1cqw;
    padding: 0.3cqw 1cqw;
  }

  .lcd .read {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    line-height: 1;
  }

  .lcd .r {
    font-size: 6.6cqw;
    font-weight: 500;
    color: #ffc21a;
  }

  .lcd .u {
    font-size: 3.3cqw;
    color: #ffc21a;
    margin-top: 0.6cqw;
  }

  .lcd .bot {
    background: #3b4b5c;
    color: #fff;
    font-size: 1.9cqw;
    padding: 0.4cqw 1cqw;
  }

  .lcd .bot span {
    color: #ffc21a;
  }

  .lcd .sk {
    position: absolute;
    right: 0.8cqw;
    bottom: 4.2cqw;
    font-size: 1.5cqw;
    color: #9fb0bf;
  }

  .under {
    display: flex;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: var(--sp-2);
    margin-top: var(--sp-1);
    font-size: var(--fs-xs);
    color: var(--text-dim);
  }

  .card {
    background: var(--ink-2);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    padding: var(--sp-4);
  }

  .count {
    display: flex;
    justify-content: space-between;
    gap: var(--sp-2);
    font-size: var(--fs-s);
    font-weight: 600;
    color: var(--text-dim);
  }

  .dots {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    margin: var(--sp-2) 0 var(--sp-3);
  }

  .dots i {
    width: 22px;
    height: 6px;
    border-radius: 3px;
    background: var(--line-strong);
  }

  .dots i.done {
    background: var(--live);
  }

  .dots i.cur {
    background: var(--spot);
  }

  .big {
    font-size: clamp(1.3rem, 3vw, 1.65rem);
    line-height: 1.2;
    font-weight: 650;
    margin: 0 0 var(--sp-2);
  }

  .why {
    color: var(--text-dim);
    font-size: var(--fs-s);
    margin: 0 0 var(--sp-2);
  }

  .why strong {
    color: var(--text);
  }

  .safety {
    margin: 0 0 var(--sp-3);
    padding: var(--sp-2) var(--sp-3);
    border-left: 4px solid var(--down);
    background: var(--down-soft);
    border-radius: var(--radius-s);
    font-size: var(--fs-s);
  }

  .safety strong:first-child {
    color: var(--down);
  }

  .live {
    margin: 0 0 var(--sp-2);
    font-size: var(--fs-s);
  }

  .expect {
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
    padding: var(--sp-2) var(--sp-3);
    margin: var(--sp-2) 0;
  }

  .expect label {
    display: block;
    font-weight: 600;
    font-size: var(--fs-s);
    margin-bottom: var(--sp-1);
  }

  .expect input {
    font: inherit;
    font-size: 1.1rem;
    width: 100%;
    max-width: 240px;
    min-height: 48px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink);
    color: var(--text);
  }

  .verdict {
    font-weight: 650;
    margin: var(--sp-1) 0 0;
  }

  .verdict.ok {
    color: var(--up);
  }

  .verdict.bad {
    color: var(--down);
  }

  pre {
    white-space: pre-wrap;
    background: var(--ink);
    border-radius: var(--radius-s);
    padding: var(--sp-2) var(--sp-3);
    font-size: var(--fs-s);
    margin: var(--sp-2) 0 0;
  }

  .copy {
    margin-top: var(--sp-2);
  }

  .nav {
    display: grid;
    grid-template-columns: 1fr 1.6fr;
    gap: var(--sp-2);
    margin-top: var(--sp-3);
  }

  .nav .btn {
    min-height: 52px;
    font-size: var(--fs-m);
  }

  .nav .next {
    background: var(--live);
    border-color: var(--live);
    color: var(--on-live);
  }

  .nav .btn:disabled {
    opacity: 0.4;
    cursor: default;
  }

  /* on a phone the step buttons stay under the thumb */
  @media (max-width: 1099px) {
    .nav {
      position: sticky;
      bottom: 0;
      background: var(--ink-2);
      padding: var(--sp-2) 0 calc(var(--sp-1) + var(--safe-b, 0px));
      margin-bottom: calc(-1 * var(--sp-2));
    }
  }

  .info {
    border-top: 1px solid var(--line);
    margin-top: var(--sp-3);
    padding-top: var(--sp-3);
  }

  .info h2 {
    margin: 0 0 var(--sp-1);
  }

  .info p {
    margin: 0 0 var(--sp-1);
    font-size: var(--fs-s);
  }

  .info .src {
    color: var(--text-dim);
    font-size: var(--fs-xs);
  }

  .sources {
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  .sources h2 {
    color: var(--text);
    margin: var(--sp-3) 0 var(--sp-1);
  }

  .sources ul {
    margin: 0;
    padding-left: var(--sp-4);
  }
</style>
