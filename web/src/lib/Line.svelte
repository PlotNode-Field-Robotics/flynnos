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

    // power, from the Home Assistant tile named for the battery (a value only
    // while the link is alive and the ask worked)
    const t = tiles.data;
    if (t?.configured && !tiles.failed) {
      if (t.link === 'up') {
        for (const row of t.tiles) {
          const e = row.entities.find((x) => /battery/i.test(x.label) && x.status === 'ok' && x.state !== null);
          if (e && row.state === 'fresh') {
            add('battery', `${e.label} ${showValue(e.state ?? '')}${e.unit ?? ''}.`, 'h-tiles');
            break;
          }
        }
      } else if (t.link !== 'connecting') {
        add('ha', 'Home Assistant is not answering.', 'h-tiles');
      }
    }

    // what waits on Flynn, and what changed
    if (light.digest) {
      const n = l.waiting;
      add(
        'waiting',
        n === 0 ? 'Nothing waits on you.' : n === 1 ? 'One waiting on you.' : `${n} waiting on you.`,
        'h-needs',
      );
      const d = light.digest;
      if (d.mode === 'mark') {
        add(
          'changes',
          d.changed_total === 0
            ? 'Nothing new since you looked.'
            : `${d.changed_total} change${d.changed_total === 1 ? '' : 's'} since you looked.`,
          'h-digest',
        );
      }
    }
    return out;
  });

  function jump(e: MouseEvent, id: string) {
    const el = document.getElementById(id);
    if (!el) return; // the part is not on the page yet: let the click do nothing
    e.preventDefault();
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

  .line[data-light='needs'] a[data-phrase='state'] {
    color: var(--needs);
  }

  .line[data-light='stale'] a[data-phrase='state'],
  .line[data-light='unknown'] a[data-phrase='state'] {
    color: var(--text-dim);
  }
</style>
