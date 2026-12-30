<script lang="ts">
  // The files that are on no ticket or page (FT-1554), so they can be looked
  // at and forgotten, one at a time or a chosen set on one passkey check. Those never attached to anything and
  // those taken off something are two groups. Nothing here is deleted by itself
  // (F-104), and nothing says a file is not wanted: it may be there on purpose.
  import { onMount } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import FileMore from './FileMore.svelte';
  import ForgetFile from './ForgetFile.svelte';
  import ForgetFiles from './ForgetFiles.svelte';
  import { listLoose, MAX_SET, type LooseFile, type LooseList } from './forget';
  import { sizeText } from './item';
  import LooseView from './LooseView.svelte';
  import { viewKind } from './looseView';
  import { itemHref } from './router.svelte';

  let { onchanged }: { /** Read the page behind again. */ onchanged: () => void } = $props();

  let list = $state<LooseList | null>(null);
  let failed = $state(false);
  let sheet: ReturnType<typeof ForgetFile> | undefined = $state();
  let setSheet: ReturnType<typeof ForgetFiles> | undefined = $state();
  /** Tick boxes are shown; nothing is ticked until Flynn ticks it. */
  let choosing = $state(false);
  const ticked = new SvelteSet<string>();
  const chosen = $derived(list?.files.filter((f) => ticked.has(f.blob)) ?? []);
  const full = $derived(chosen.length >= MAX_SET);
  const day = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium' });

  async function read() {
    failed = false;
    try {
      list = await listLoose();
      // a tick never outlives its row
      const here = new Set(list.files.map((f) => f.blob));
      for (const b of ticked) if (!here.has(b)) ticked.delete(b);
    } catch {
      failed = true;
    }
  }
  onMount(() => void read());

  function tick(blob: string, on: boolean) {
    if (on) ticked.add(blob);
    else ticked.delete(blob);
  }

  /** What a group's one button does now: tick as many of it as the cap
   * allows, or, when those are ticked, untick the group. */
  function groupButton(files: LooseFile[]) {
    const mine = files.filter((f) => ticked.has(f.blob)).length;
    const most = Math.min(files.length, MAX_SET - ticked.size + mine);
    const untick = mine > 0 && mine >= most;
    const n = files.length;
    const label = untick
      ? mine < n ? 'Untick all' : `Untick all in this group (${n})`
      : most > 0 && most < n ? `Tick the first ${most} of ${n}` : `Tick all in this group (${n})`;
    return { untick, label, idle: !untick && most === 0 };
  }

  function tickGroup(files: LooseFile[]) {
    const { untick } = groupButton(files);
    for (const f of files) {
      if (untick) ticked.delete(f.blob);
      else if (ticked.size < MAX_SET) ticked.add(f.blob);
    }
  }

  function choose(on: boolean) {
    choosing = on;
    ticked.clear();
  }

  const hexOf = (f: LooseFile) => f.blob.replace('blob:sha256:', '');
  const nameOf = (f: LooseFile) => (f.name_hidden ? 'Name not shown' : f.names.join(', ') || 'No name');
  const groups = $derived(
    list
      ? [
          { id: 'never', title: 'Never attached to anything', count: list.never, files: list.files.filter((f) => f.never_used) },
          { id: 'removed', title: 'From something that was removed', count: list.total - list.never, files: list.files.filter((f) => !f.never_used) },
        ].filter((g) => g.count)
      : [],
  );
</script>

<section class="loose" aria-labelledby="loose-h" data-testid="loose-files">
  <h2 id="loose-h" class="group">Files not attached to anything</h2>
  <p>They stay until you forget them.</p>
  {#if failed}
    <p role="alert">The list could not be loaded. Check the connection.</p>
    <button type="button" class="btn" onclick={() => void read()}>Try again</button>
  {:else if !list}
    <p class="hint" role="status">Loading the list.</p>
  {:else}
    {#if !list.files.length}
      <p data-testid="loose-empty">There are no such files now.</p>
    {:else}
      <button type="button" class="btn" onclick={() => choose(!choosing)}>{choosing ? 'Stop choosing' : 'Choose files'}</button>
      {#each groups as g (g.id)}
        <section aria-labelledby={`loose-${g.id}-h`} data-testid={`loose-${g.id}`}>
          <h3 id={`loose-${g.id}-h`}>{g.title} ({g.count})</h3>
          {#if !g.files.length}<p class="hint">These are not shown: the list is full with the files above.</p>{/if}
          {#if choosing && g.files.length}
            {@const b = groupButton(g.files)}
            <button type="button" class="btn btn-quiet" disabled={b.idle} onclick={() => tickGroup(g.files)}>{b.label}</button>
          {/if}
          <ul>
            {#each g.files as f (f.blob)}
              <li data-loose={hexOf(f)}>
                {#if choosing}
                  <label class="tick">
                    <input type="checkbox" checked={ticked.has(f.blob)} disabled={full && !ticked.has(f.blob)} onchange={(e) => tick(f.blob, e.currentTarget.checked)} />
                    <strong>{nameOf(f)}</strong>
                  </label>
                {:else}
                  <p><strong>{nameOf(f)}</strong></p>
                {/if}
                <p class="hint">{f.mime}, {sizeText(f.size)}</p>
                <p class="hint">Uploaded {day.format(new Date(f.uploaded.at))} by {f.uploaded.by}</p>
                {#if f.from?.removed_at}
                  <p>was on {f.from.item}, removed {day.format(new Date(f.from.removed_at))}</p>
                {:else if f.from}
                  <p>taken off <a href={itemHref(f.from.item)}>{f.from.item}</a></p>
                {/if}
                {#each f.older ?? [] as id (id)}<p>An older version of <a href={itemHref(id)}>{id}</a> uses this.</p>{/each}
                {#if !f.name_hidden}
                  {@const kind = viewKind(f.mime, f.names[0] ?? '', f.size)}
                  {#if kind}<LooseView hex={hexOf(f)} name={f.names[0] ?? 'the file'} {kind} />{/if}
                  <a href={`/api/v1/owner/files/${hexOf(f)}`} download>Download to look at it</a>
                {/if}
                {#if !choosing}<FileMore name={f.names[0] ?? `the file of ${sizeText(f.size)}`} onforget={() => sheet?.open(hexOf(f))} />{/if}
              </li>
            {/each}
          </ul>
        </section>
      {/each}
      {#if list.total > list.files.length}<p class="hint">{list.files.length} of {list.total} are shown.</p>{/if}
      {#if choosing}
        <div class="bar" data-testid="loose-bar">
          {#if full}<p class="hint" role="status">{MAX_SET} is the most at once.</p>{/if}
          <button type="button" class="btn" disabled={!chosen.length} onclick={() => setSheet?.open(chosen)}>Forget {chosen.length} {chosen.length === 1 ? 'file' : 'files'}…</button>
        </div>
      {/if}
    {/if}
    {#if list.hidden}
      <p class="hint">{list.hidden} more {list.hidden === 1 ? 'file is' : 'files are'} used only by records that are not shown here.</p>
    {/if}
  {/if}
</section>

<ForgetFile
  bind:this={sheet}
  onchanged={() => {
    void read();
    onchanged();
  }}
/>

<ForgetFiles
  bind:this={setSheet}
  onchanged={() => {
    void read();
    onchanged();
  }}
  onfinished={() => choose(false)}
/>

<style>
  .loose {
    overflow-wrap: anywhere;
  }

  ul {
    list-style: none;
    padding: 0;
  }

  li {
    border-top: 1px solid var(--line);
    padding: var(--sp-2) 0;
  }

  li p {
    margin: 0;
  }

  .tick {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 44px;
  }

  .bar {
    position: sticky;
    bottom: 0;
    background: var(--glass-solid);
    padding: var(--sp-2) 0;
  }

  a {
    display: inline-flex;
    align-items: center;
    min-height: 44px;
  }
</style>
