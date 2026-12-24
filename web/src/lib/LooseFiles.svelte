<script lang="ts">
  // The files that are on no ticket or page (FT-1554), so they can be looked
  // at and, one at a time, forgotten. Those never attached to anything and
  // those taken off something are two groups. Nothing here is deleted by itself
  // (F-104), and nothing says a file is not wanted: it may be there on purpose.
  import { onMount } from 'svelte';
  import FileMore from './FileMore.svelte';
  import ForgetFile from './ForgetFile.svelte';
  import { listLoose, type LooseFile, type LooseList } from './forget';
  import { sizeText } from './item';
  import { itemHref } from './router.svelte';

  let { onchanged }: { /** Read the page behind again. */ onchanged: () => void } = $props();

  let list = $state<LooseList | null>(null);
  let failed = $state(false);
  let sheet: ReturnType<typeof ForgetFile> | undefined = $state();
  const day = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium' });

  async function read() {
    failed = false;
    try {
      list = await listLoose();
    } catch {
      failed = true;
    }
  }
  onMount(() => void read());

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
      {#each groups as g (g.id)}
        <section aria-labelledby={`loose-${g.id}-h`} data-testid={`loose-${g.id}`}>
          <h3 id={`loose-${g.id}-h`}>{g.title} ({g.count})</h3>
          {#if !g.files.length}<p class="hint">These are not shown: the list is full with the files above.</p>{/if}
          <ul>
            {#each g.files as f (f.blob)}
              <li data-loose={hexOf(f)}>
                <p><strong>{nameOf(f)}</strong></p>
                <p class="hint">{f.mime}, {sizeText(f.size)}</p>
                <p class="hint">Uploaded {day.format(new Date(f.uploaded.at))} by {f.uploaded.by}</p>
                {#if f.from?.removed_at}
                  <p>was on {f.from.item}, removed {day.format(new Date(f.from.removed_at))}</p>
                {:else if f.from}
                  <p>taken off <a href={itemHref(f.from.item)}>{f.from.item}</a></p>
                {/if}
                {#each f.older ?? [] as id (id)}<p>An older version of <a href={itemHref(id)}>{id}</a> uses this.</p>{/each}
                {#if !f.name_hidden}<a href={`/api/v1/owner/files/${hexOf(f)}`} download>Download to look at it</a>{/if}
                <FileMore name={f.names[0] ?? `the file of ${sizeText(f.size)}`} onforget={() => sheet?.open(hexOf(f))} />
              </li>
            {/each}
          </ul>
        </section>
      {/each}
      {#if list.total > list.files.length}<p class="hint">{list.files.length} of {list.total} are shown.</p>{/if}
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

  a {
    display: inline-flex;
    align-items: center;
    min-height: 44px;
  }
</style>
