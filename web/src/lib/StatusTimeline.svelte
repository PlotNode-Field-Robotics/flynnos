<script lang="ts">
  // The status updates as a vertical timeline, newest first (FT-677): when,
  // how it stands, what was done, by whom, and links to what it is about. It
  // draws what it is given; the page loads and refreshes the rows. The one
  // thing it fetches itself is the drawn body of an update the list left
  // undrawn, when asked.
  import { sayWho } from './changes';
  import { ago } from './greeting';
  import Linked from './Linked.svelte';
  import Markdown from './Markdown.svelte';
  import { itemHref, openItem } from './router.svelte';
  import { getDrawn, HEALTH_WORD, type Drawn, type StatusPage } from './statusUpdates';

  let { page, busy, onolder }: { page: StatusPage; busy: boolean; onolder: () => void } = $props();

  const when = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

  let fetched = $state<Record<string, Drawn>>({});
  let failed = $state('');
  const undrawn = $derived(page.updates.filter((u) => u.drawn_left_out && !fetched[u.id]));

  async function show(id: string) {
    failed = '';
    try {
      const d = await getDrawn(id);
      if (!d) throw new Error('not drawn');
      fetched[id] = d;
      document.getElementById(`update-${id}`)?.scrollIntoView({ block: 'start' });
    } catch {
      failed = id;
    }
  }
</script>

{#if undrawn.length}
  <div class="undrawn" data-testid="status-undrawn">
    <p class="ref">
      {undrawn.length} more {undrawn.length === 1 ? 'update is' : 'updates are'} not drawn here. Show:
    </p>
    {#each undrawn as u (u.id)}
      <button class="btn" type="button" onclick={() => void show(u.id)}>{u.id}</button>
    {/each}
    {#if failed}<p class="ref" role="alert">{failed} could not be drawn. Try again.</p>{/if}
  </div>
{/if}
<ol class="log" aria-label="Status updates">
  {#each page.updates as u (u.id)}
    {@const drawn = u.drawn ?? fetched[u.id]}
    <li class="update" id="update-{u.id}" data-testid="status-update" data-id={u.id}>
      <div class="meta">
        <time datetime={new Date(u.at_ms).toISOString()}>{when.format(u.at_ms)}</time>
        <span>{ago((page.now_ms - u.at_ms) / 1000)}</span>
        {#if u.health}<span class="health" data-health={u.health}>{HEALTH_WORD[u.health] ?? u.health}</span>{/if}
      </div>
      <h3><Linked text={u.title ?? u.id} /></h3>
      {#if u.judgement}<p class="judgement"><Linked text={u.judgement} /></p>{/if}
      {#if u.body}<Markdown source={u.body} ids />{/if}
      {#if u.drawn_left_out && !drawn}
        <p class="ref">Its body is drawn from the ledger; only the newest updates are drawn here.</p>
      {/if}
      {#if drawn}
        <div class="drawn" data-testid="status-drawn">
          {#each drawn.sections as s (s.key)}
            <section aria-label={s.title}>
              <h4>{s.title}</h4>
              <ul>
                {#each s.rows as r (r.id)}
                  <li>
                    {#if r.title}
                      <a class="row" href={itemHref(r.id)} onclick={(e) => openItem(e, r.id)}
                        ><span class="id">{r.id}</span> {r.title}</a
                      >
                    {:else}
                      <span class="id">{r.id}</span>
                    {/if}
                    <ul class="lines">
                      {#each r.lines as l, n (n)}
                        <li><Linked text={l.text} /> <span class="ref">{l.ref}</span></li>
                      {/each}
                      {#if r.more}<li class="ref">and {r.more} more</li>{/if}
                    </ul>
                  </li>
                {/each}
              </ul>
              {#if s.more}<p class="ref">and {s.more} more</p>{/if}
            </section>
          {:else}
            {#if !drawn.cut}<p class="ref">Nothing was recorded in this range.</p>{/if}
          {/each}
          {#if drawn.cut}<p class="ref">Some rows are left out here to keep the page small.</p>{/if}
        </div>
      {/if}
      {#if u.items.length}
        <ul class="about" aria-label="About">
          {#each u.items as i (i.id)}
            <li><a href={itemHref(i.id)} onclick={(e) => openItem(e, i.id)}><span class="id">{i.id}</span> {i.title ?? ''}</a></li>
          {/each}
        </ul>
      {/if}
      <p class="by">
        {sayWho(u.who)}{u.edited ? `, corrected ${when.format(u.edited.at_ms)} by ${u.edited.by}` : ''}
      </p>
    </li>
  {/each}
</ol>
{#if page.next}
  <button class="btn older" type="button" disabled={busy} onclick={onolder}>{busy ? 'Loading' : 'Show older'}</button>
{/if}

<style>
  .log {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  .update {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: 0 0 var(--sp-5) var(--sp-5);
    border-left: 2px solid var(--line-strong);
    margin-left: 5px;
    min-width: 0;
  }

  .update:last-child {
    padding-bottom: 0;
  }

  .update::before {
    content: '';
    position: absolute;
    left: -7px;
    top: 0.35em;
    width: 12px;
    height: 12px;
    border-radius: 50%;
    background: var(--ink-3);
    border: 2px solid var(--text-dim);
  }

  .update:first-child::before {
    background: var(--live);
    border-color: var(--live);
  }

  .meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-1) var(--sp-3);
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  time {
    color: var(--text);
    font-weight: 600;
  }

  .health {
    padding: 0 var(--sp-2);
    border-radius: var(--radius-s);
    border: 1px solid currentColor;
  }

  .health[data-health='on_track'] {
    color: var(--up);
  }

  .health[data-health='at_risk'] {
    color: var(--needs);
  }

  .health[data-health='off_track'] {
    color: var(--down);
  }

  .health[data-health='complete'] {
    color: var(--live);
  }

  h3 {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .undrawn {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  .undrawn p,
  .judgement,
  .drawn p,
  .update > p.ref,
  h4 {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .drawn {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    min-width: 0;
  }

  .drawn ul {
    list-style: none;
    margin: 0;
    padding: 0;
    overflow-wrap: anywhere;
  }

  .drawn .lines {
    padding-left: var(--sp-3);
  }

  .row {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 44px;
  }

  .ref {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .about {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
  }

  .about a {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 44px;
    overflow-wrap: anywhere;
  }

  .id {
    flex: none;
    font-family: var(--font-mono);
    font-size: var(--fs-s);
  }

  .by {
    margin: 0;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .older {
    align-self: flex-start;
  }
</style>
