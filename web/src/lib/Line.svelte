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

  const phrases = $derived.by((): Phrase[] => {
    const l = lightNow();
    const out: Phrase[] = [];
    const add = (key: string, text: string, target: string) => out.push({ key, text, target });

    // how things are overall
    if (l.state === 'ok') add('state', 'All quiet.', 'h-health');
    else if (l.state === 'needs') add('state', 'Something needs a look.', l.waiting > 0 ? 'h-needs' : 'h-health');
    else if (l.state === 'stale') add('state', 'Readings are old.', 'h-health');
    else add('state', 'No readings yet.', 'h-health');

    // the machines, only when the server said so
    if (l.arcadeNeeds) add('arcade', 'ARCADE needs a look.', 'h-health');
    if (l.devicesDown > 0) {
      add('devices', l.devicesDown === 1 ? '1 device is down.' : `${l.devicesDown} devices are down.`, 'h-health');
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

    // what waits on Flynn, and what changed. "Nothing" is a claim only a fresh
    // answer can make: from an old or failed one the Line says nothing of the
    // kind, and a count that is kept is marked old.
    if (light.digest) {
      const tag = l.old ? ' (old reading)' : '';
      const n = l.waiting;
      if (n > 0) add('waiting', `${n === 1 ? 'One waiting' : `${n} waiting`} on you${tag}.`, 'h-needs');
      else if (!l.old) add('waiting', 'Nothing waits on you.', 'h-needs');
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
    <a href={`#${p.target}`} data-phrase={p.key} onclick={(e) => jump(e, p.target)}>{p.text}</a>{' '}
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

  .line[data-light='needs'] a[data-phrase='state'] {
    color: var(--needs);
  }

  .line[data-light='stale'] a[data-phrase='state'],
  .line[data-light='unknown'] a[data-phrase='state'] {
    color: var(--text-dim);
  }
</style>
