<script lang="ts">
  // The assets that wait for Flynn's confirm (FT-2012). One passkey check
  // shows the serial, plate and VIN of up to 25; he ticks the right ones; a
  // second check confirms the ticked set, each at the version shown. Only a
  // row whose values are on screen can be ticked. Nothing shown is stored: it
  // goes when the page is hidden or left, or the asset changes.
  import { assetWord, type AssetRow } from './assetList';
  import { reveal, type Hidden } from './assetProof';
  import { confirmAssets } from './auth';
  import { getItem } from './item';
  import { failText, saveOp } from './ticketEdit';

  /** As many as one passkey check takes (the server's cap). */
  const MAX = 25;

  let { waiting, onchanged }: { waiting: AssetRow[]; onchanged: () => unknown } = $props();

  interface Seen {
    v: string;
    row: Hidden;
  }
  interface Fix {
    serial?: string;
    plate?: string;
  }

  let seen = $state.raw<Record<string, Seen>>({});
  let ticked = $state<Record<string, boolean>>({});
  let fixes = $state<Record<string, Fix>>({});
  let busy = $state(false);
  let error = $state('');
  let note = $state('');

  const batch = $derived(waiting.slice(0, MAX));
  /** The values of a row, only while it is at the version they were read at. */
  const values = (a: AssetRow): Hidden | null => {
    const s = seen[a.id];
    return s && s.v === a.v ? s.row : null;
  };
  const chosen = $derived(batch.filter((a) => values(a) && (ticked[a.id] || fixes[a.id])));

  function clear() {
    seen = {};
    ticked = {};
    fixes = {};
  }

  // how often the page was hidden: values asked for before that are dropped
  let hides = 0;

  $effect(() => {
    const hide = () => {
      if (document.visibilityState !== 'hidden') return;
      hides += 1;
      clear();
    };
    document.addEventListener('visibilitychange', hide);
    return () => document.removeEventListener('visibilitychange', hide);
  });

  async function show() {
    if (busy) return;
    busy = true;
    error = note = '';
    clear();
    const asked = batch.flatMap((a) => (a.v ? [{ id: a.id, version: a.v }] : []));
    const at = hides;
    try {
      const got = await reveal(asked);
      if (hides !== at || document.visibilityState === 'hidden') return;
      const next: Record<string, Seen> = {};
      const moved: string[] = [];
      for (const row of got) {
        const at = asked.find((a) => a.id === row.id);
        if (row.changed) moved.push(row.id);
        else if (at) next[row.id] = { v: at.version, row };
      }
      seen = next;
      if (moved.length > 0) {
        note = `Changed since the list was read, so not shown: ${moved.join(', ')}.`;
        await onchanged();
      }
    } catch (err) {
      if (err instanceof DOMException) error = 'The passkey check did not finish, so nothing is shown.';
      else error = failText(err);
    } finally {
      busy = false;
    }
  }

  function wrong(a: AssetRow) {
    const row = values(a);
    if (!row) return;
    ticked[a.id] = false;
    fixes[a.id] = { ...(row.serial ? { serial: row.serial } : {}), ...(row.plate ? { plate: row.plate } : {}) };
  }

  /** The values typed over wrong ones; none when nothing was changed. */
  function typed(fix: Fix, before: Hidden): Record<string, string> {
    const set: Record<string, string> = {};
    for (const k of ['serial', 'plate'] as const) {
      const value = fix[k]?.trim();
      if (value && value !== before[k]) set[k] = value;
    }
    return set;
  }

  /**
   * Save what Flynn typed, as his own edit. The version to confirm is the one
   * right after that edit: if anything else changed too, the asset is left for
   * another look.
   */
  async function corrected(id: string, v: string, set: Record<string, string>, saved: string[]): Promise<string | null> {
    await saveOp({ op: 'update', id, expected_version: v, set }, 'corrected on the assets list');
    saved.push(id);
    const now = (await getItem(id)).v;
    return now === `v:${Number(v.slice(2)) + 1}` ? now : null;
  }

  async function confirmTicked() {
    if (busy || chosen.length === 0) return;
    busy = true;
    error = note = '';
    // fixed now: a reload while this runs changes nothing that is sent
    const picked = chosen.flatMap((a) => {
      const s = seen[a.id];
      return s ? [{ id: a.id, v: s.v, set: fixes[a.id] ? typed(fixes[a.id]!, s.row) : null }] : [];
    });
    const out: string[] = [];
    // corrections are saved before the touch and stay saved without it
    const saved: string[] = [];
    const kept = () => (saved.length > 0 ? ` Your corrections to ${saved.join(', ')} were saved; they still wait for your confirm.` : '');
    try {
      const send: { id: string; version: string }[] = [];
      for (const p of picked) {
        if (!p.set) send.push({ id: p.id, version: p.v });
        else {
          // "this is wrong" with nothing typed is never a confirm
          const version = Object.keys(p.set).length > 0 ? await corrected(p.id, p.v, p.set, saved) : null;
          if (version) send.push({ id: p.id, version });
          else out.push(p.id);
        }
      }
      if (send.length === 0) {
        note = `Nothing was confirmed. Look again at ${out.join(', ')}. A wrong value needs a new one typed over it.` + kept();
        return;
      }
      await confirmAssets(send, 'confirmed on the assets list', (dropped) => {
        out.push(...dropped);
        if (out.length > 0) note = `Left out, not confirmed: ${out.join(', ')}. Look at them again.`;
      });
      note = `Confirmed ${picked.length - out.length}.` + (out.length > 0 ? ` Left out: ${out.join(', ')}. Look at them again.` : '');
      clear();
    } catch (err) {
      if (err instanceof DOMException) error = 'The passkey check did not finish, so nothing was confirmed.' + kept();
      else if ((err as { status?: number }).status === 409) {
        error = 'Something changed after your check, so nothing was confirmed. Look again.' + kept();
        clear();
      } else error = failText(err) + kept();
    } finally {
      busy = false;
      await onchanged();
    }
  }
</script>

{#if waiting.length > 0 || note || error}
  <section class="queue" aria-label="Waiting for your confirm">
    <h2>Waiting for your confirm ({waiting.length})</h2>
    {#if waiting.length > MAX}<p class="hint">Showing {MAX} of {waiting.length}.</p>{/if}
    <ul>
      {#each batch as a (a.id)}
        {@const row = values(a)}
        {@const fix = fixes[a.id]}
        <li data-waiting={a.id}>
          <div class="head">
            {#if row && !fix}
              <input type="checkbox" aria-label={`Right: ${a.name ?? a.id}`} bind:checked={ticked[a.id]} disabled={busy} />
            {/if}
            <a href={`/i/${a.id}`}>{a.name ?? a.id} <span class="mono">{a.id}</span></a>
          </div>
          <p class="hint">{[a.type && assetWord(a.type), a.make, a.model].filter(Boolean).join(' · ')}</p>
          {#if row}
            <dl>
              {#each [['serial', 'Serial number', row.serial], ['plate', 'Licence plate', row.plate], ['vin', 'VIN', row.vin]] as const as [key, label, value] (key)}
                {#if value}
                  <dt>{label}{a.unchecked?.includes(key) ? ' (new)' : ''}</dt>
                  <dd class="mono">{value}</dd>
                {/if}
              {/each}
            </dl>
            {#if fix}
              {#if fix.serial !== undefined}
                <label>Right serial number <input autocomplete="off" bind:value={fix.serial} disabled={busy} /></label>
              {/if}
              {#if fix.plate !== undefined}
                <label>Right licence plate <input autocomplete="off" bind:value={fix.plate} disabled={busy} /></label>
              {/if}
              <p class="hint">Anything else wrong: open the asset.</p>
              <button class="btn" type="button" disabled={busy} onclick={() => delete fixes[a.id]}>Leave it waiting</button>
            {:else if row.serial || row.plate}
              <button class="btn" type="button" disabled={busy} onclick={() => wrong(a)}>This is wrong</button>
            {/if}
          {/if}
        </li>
      {/each}
    </ul>
    {#if waiting.length > 0}
      <div class="acts">
        <button class="btn" type="button" disabled={busy} onclick={() => void show()}>Show serial, plate and VIN</button>
        <button class="btn btn-primary" type="button" disabled={busy || chosen.length === 0} onclick={() => void confirmTicked()}>
          Confirm {chosen.length}
        </button>
      </div>
    {/if}
    {#if note}<p role="status">{note}</p>{/if}
    {#if error}<p class="bad" role="alert">{error}</p>{/if}
  </section>
{/if}

<style>
  .queue {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-3) var(--sp-4);
    border-radius: var(--radius);
    border: 1px solid var(--needs);
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  li {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--sp-1);
    padding: var(--sp-2) 0;
    border-bottom: 1px solid var(--line);
    overflow-wrap: anywhere;
  }

  .head {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    min-height: 44px;
  }

  .head input {
    flex: none;
    width: 24px;
    height: 24px;
  }

  dl {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: var(--sp-1) var(--sp-3);
    margin: 0;
  }

  dt,
  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  dd {
    margin: 0;
  }

  label input {
    min-height: 44px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-2);
  }

  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .bad {
    color: var(--needs);
  }
</style>
