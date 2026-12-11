<script lang="ts">
  // Profile (FT-541): Flynn's own look on this device: Appearance (theme,
  // text size, motion; only here, FT-541 audit), how the side menu sits
  // (docked, auto or hidden, like Home Assistant's), and the way to Security.
  // Every other setting is on Settings. Every Portal session is Flynn, so the
  // name is his.
  import { MOTIONS, SIZES, THEMES, appearance, setMotion, setSize, setTheme } from '../lib/appearance.svelte';
  import { hrefFor, linkClick } from '../lib/router.svelte';
  import { LAYOUTS, setLayout, shell } from '../lib/shell.svelte';
</script>

<div class="page">
  <h1>Profile</h1>
  <p class="who"><span class="avatar" aria-hidden="true">F</span><span>Flynn</span></p>

  <section class="sec" aria-labelledby="profile-theme-h">
    <h2 id="profile-theme-h">Theme</h2>
    <p class="hint">Kept on this device only. Each device keeps its own.</p>
    <div class="choices themes" role="group" aria-labelledby="profile-theme-h">
      {#each THEMES as t (t.id)}
        <button
          type="button"
          class="choice"
          data-profile-theme={t.id}
          aria-pressed={appearance.theme === t.id}
          onclick={() => setTheme(t.id)}
        >
          <span class="name">{t.name}</span>
          <span class="hint">{t.note}</span>
        </button>
      {/each}
    </div>
  </section>

  <section class="sec" aria-labelledby="profile-size-h">
    <h2 id="profile-size-h">Text size</h2>
    <div class="choices" role="group" aria-labelledby="profile-size-h">
      {#each SIZES as z (z.id)}
        <button type="button" class="choice size" data-size-choice={z.id} aria-pressed={appearance.size === z.id} onclick={() => setSize(z.id)}>
          {z.name}
        </button>
      {/each}
    </div>
    <p class="sample">Sample: the quick brown fox jumps over the lazy dog.</p>
  </section>

  <section class="sec" aria-labelledby="profile-motion-h">
    <h2 id="profile-motion-h">Motion</h2>
    <div class="choices" role="group" aria-labelledby="profile-motion-h">
      {#each MOTIONS as m (m.id)}
        <button
          type="button"
          class="choice size"
          data-motion-choice={m.id}
          aria-pressed={appearance.motion === m.id}
          onclick={() => setMotion(m.id)}
        >
          {m.name}
        </button>
      {/each}
    </div>
  </section>

  <section class="sec" aria-labelledby="profile-menu-h">
    <h2 id="profile-menu-h">Side menu</h2>
    <p class="hint">Kept on this device only. On a phone the menu is always behind the menu button.</p>
    <div class="choices" role="group" aria-labelledby="profile-menu-h">
      {#each LAYOUTS as l (l.id)}
        <button
          type="button"
          class="choice"
          data-sidebar-layout={l.id}
          aria-pressed={shell.layout === l.id}
          onclick={() => setLayout(l.id)}
        >
          <span class="name">{l.name}</span>
          <span class="hint">{l.note}</span>
        </button>
      {/each}
    </div>
  </section>

  <section class="sec" aria-labelledby="profile-sec-h">
    <h2 id="profile-sec-h">Security</h2>
    <p class="hint">Passkeys, signed-in devices, agent tokens and signing out are on the Security page.</p>
    <p><a class="btn" href={hrefFor('security')} onclick={(e) => linkClick(e, 'security')}>Open Security</a></p>
  </section>
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-5);
  }

  .who {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    font-weight: 600;
  }

  .avatar {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 40px;
    height: 40px;
    border-radius: 50%;
    background: var(--live-soft);
    color: var(--live);
    font-weight: 700;
  }

  .sec {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    max-width: 60ch;
  }

  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .choices {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .choice {
    display: flex;
    flex: 1 1 12rem;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
    min-height: 44px;
    min-width: 44px;
    padding: var(--sp-2) var(--sp-4);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    text-align: left;
  }

  .choice:hover {
    border-color: var(--live);
  }

  .choice[aria-pressed='true'] {
    border-color: var(--live);
    background: var(--live-soft);
    box-shadow: inset 0 0 0 1px var(--live);
  }

  .name {
    font-weight: 600;
  }

  .size {
    flex: 0 1 auto;
    align-items: center;
    justify-content: center;
    font-weight: 600;
  }

  .sample {
    margin: 0;
    color: var(--text-dim);
  }

  .btn {
    color: var(--text);
  }
</style>
