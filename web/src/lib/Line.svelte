<script lang="ts">
  // "The Line" (FT-264): one sentence at the top of Home, put together from
  // fixed templates and the real answers (the light's own store and the
  // tiles). No model writes it. A phrase is only there when its value is: no
  // value, no phrase (RL-16). Each phrase is a link that jumps to the part of
  // the page it is about.
  import { lightNow, light } from './light.svelte';
  import { showValue, tiles } from './homeTiles.svelte';

  interface Phrase {
    key: string;
    text: string;
    target: string;
  }

  /** The most down watches named; the rest are counted. */
  const NAMED = 3;

  const phrases = $derived.by((): Phrase[] => {
    const l = lightNow();
    const out: Phrase[] = [];
    const add = (key: string, text: string, target: string) => out.push({ key, text, target });

    // how things are overall
    if (l.state === 'ok') add('state', 'All quiet.', 'h-health');
    // "needs": no words here; what needs a look is listed under Notifications (FT-541 audit 2)
    else if (l.state === 'stale') add('state', 'Readings are old.', 'h-health');
    else if (l.state === 'unknown') add('state', 'No readings yet.', 'h-health');

    // the machines, only when the server said so
    if (l.arcadeNeeds) add('arcade', 'ARCADE needs a look.', 'h-health');
    // the watch list, not the Devices screen's records, so the words say which
    // and Home, which draws no tile for them, names them (FT-1670)
    if (l.devicesDown > 0) {
      const one = l.devicesDown === 1;
      const what = l.downRecords ? (one ? 'device is' : 'devices are') : one ? 'watched address is' : 'watched addresses are';
      const names = l.downNames.slice(0, NAMED).join(', ');
      const more = l.devicesDown > NAMED ? `, and ${l.devicesDown - NAMED} more` : '';
      add('devices', `${l.devicesDown} ${what} down: ${names}${more}.`, 'h-health');
    }

    // power: exactly one fresh Home Assistant entity that is clearly a battery
    // percentage (unit "%" and the whole word "battery" in its label). Two
    // candidates, or none, and the Line says nothing about it.
    const t = tiles.data;
    if (t?.configured && !tiles.failed) {
      if (t.link === 'up') {
        const found = t.tiles
          .filter((row) => row.state === 'fresh')
          .flatMap((row) => row.entities)
          .filter(
            (x) =>
              x.status === 'ok' &&
              x.unit === '%' &&
              /\bbattery\b/i.test(x.label) &&
              x.state !== null &&
              /^-?\d+(\.\d+)?$/.test(x.state),
          );
        const only = found.length === 1 ? found[0] : undefined;
        if (only) add('battery', `${only.label} ${showValue(only.state ?? '')}%.`, 'h-tiles');
      } else if (t.link !== 'connecting') {
        add('ha', 'Home Assistant is not answering.', 'h-tiles');
      }
    }

    // what changed (what waits on Flynn is under Notifications, not here).
    // "Nothing" is a claim only a fresh answer can make: from an old or failed
    // one the Line says nothing of the kind, and a count that is kept is marked old.
    if (light.digest) {
      const tag = l.old ? ' (old reading)' : '';
      const d = light.digest;
      if (d.mode === 'mark') {
        if (d.changed_total > 0) {
          add('changes', `${d.changed_total} change${d.changed_total === 1 ? '' : 's'} since you looked${tag}.`, 'h-digest');
        } else if (!l.old) {
          add('changes', 'Nothing new since you looked.', 'h-digest');
        }
      }
    }
    return out;
  });

  function jump(e: MouseEvent, id: string) {
    e.preventDefault();
    const el = document.getElementById(id);
    if (!el) {
      // the part is not on the page (yet): go to the top of Home
      window.scrollTo({ top: 0 });
      return;
    }
    el.setAttribute('tabindex', '-1');
    el.scrollIntoView({ block: 'start' });
    el.focus({ preventScroll: true });
  }
</script>

<p class="line" data-testid="the-line" data-light={lightNow().state}>
  {#each phrases as p (p.key)}
    <a href={`#${p.target}`} data-phrase={p.key} onclick={(e) => jump(e, p.target)}>{p.text}</a>
  {/each}
</p>

<style>
  .line {
    display: flex;
    flex-wrap: wrap;
    column-gap: var(--sp-3);
    margin: 0;
    font-size: var(--fs-l);
  }

  a {
    display: inline-flex;
    align-items: center;
    min-height: 44px;
    color: var(--text);
    text-decoration: underline;
    text-decoration-color: var(--line-strong);
    text-underline-offset: 4px;
  }

  a:hover {
    text-decoration-color: var(--live);
  }

  .line[data-light='stale'] a[data-phrase='state'],
  .line[data-light='unknown'] a[data-phrase='state'] {
    color: var(--text-dim);
  }
</style>
