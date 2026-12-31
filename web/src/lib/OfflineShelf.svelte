<script lang="ts">
  // Offline reading (C8, FT-1035): with the server out of reach, the sign-in
  // page lists the Codex articles this device kept (lib/offlineArticles.ts)
  // and opens one read-only. Nothing here writes: the article is drawn with
  // no version, so there is no "I've read it", edit, photo or rollback.
  import Article from './Article.svelte';
  import { deviceClear } from './deviceClear.svelte';
  import { listKept, type KeptArticle } from './offlineArticles';

  let kept = $state<KeptArticle[]>([]);
  let open = $state<KeptArticle | null>(null);
  const when = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

  $effect(() => {
    // copies that should be gone and are not are never listed
    if (deviceClear.failed) {
      kept = [];
      open = null;
      return;
    }
    void listKept().then((rows) => (kept = rows));
  });
</script>

{#if open}
  <div class="reader" data-testid="offline-reader">
    <p class="bar">
      <button class="btn" type="button" onclick={() => (open = null)}>Back</button>
      <span class="hint">Offline copy, read-only. Kept {when.format(new Date(open.kept))}.</span>
    </p>
    <Article article={open.article} id={open.id} title={open.title} provenance={open.provenance} updated={open.updated} />
  </div>
{:else if kept.length}
  <section class="shelf" data-testid="offline-shelf" aria-labelledby="offline-h">
    <h2 id="offline-h">Read offline</h2>
    <p class="hint">The last {kept.length} Codex articles opened on this device. Read-only until the server is back.</p>
    <ul>
      {#each kept as k (k.id)}
        <li>
          <button type="button" data-testid="offline-article" onclick={() => (open = k)}>
            <span class="t">{k.title}</span>
            <span class="hint mono">{k.id}</span>
          </button>
        </li>
      {/each}
    </ul>
  </section>
{/if}

<style>
  .shelf {
    margin-top: var(--sp-4);
    text-align: left;
  }

  .shelf h2 {
    margin: 0 0 var(--sp-1);
    font-size: var(--fs-m);
  }

  .shelf ul {
    margin: var(--sp-2) 0 0;
    padding: 0;
    list-style: none;
  }

  .shelf button {
    display: flex;
    justify-content: space-between;
    gap: var(--sp-2);
    width: 100%;
    min-height: 44px;
    padding: 0 var(--sp-2);
    border: 0;
    border-bottom: 1px solid var(--line);
    background: none;
    color: var(--text);
    font: inherit;
    text-align: left;
  }

  .reader {
    position: fixed;
    inset: 0;
    z-index: 30;
    overflow: auto;
    padding: var(--sp-3) var(--sp-3) calc(var(--safe-b) + var(--sp-4));
    background: var(--page);
    text-align: left;
  }

  .bar {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    margin: 0 0 var(--sp-3);
  }
</style>
