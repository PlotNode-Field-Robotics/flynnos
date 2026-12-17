<script lang="ts">
  // The content of the "More" sheets.
  import { buildId, status } from './status.svelte';

  let { which }: { which: 'build' | 'install' } = $props();
</script>

{#if which === 'build'}
  <dl>
    <dt>This app</dt>
    <dd class="mono">{buildId}</dd>
    <dt>Newest on the server</dt>
    <dd class="mono">{status.webBuild ?? 'not known'}</dd>
    <dt>Server</dt>
    <dd class="mono">{status.server ?? 'not known'}</dd>
    <dt>Update</dt>
    <dd>{status.stale || status.workerWaiting ? 'Ready: reload to use it' : 'You have the newest'}</dd>
  </dl>
{:else}
  <p>
    On an iPhone, open this page in Safari, tap Share, then Add to Home Screen. On Chrome (Mac,
    Chromebook, Android), use the install icon in the address bar. Once installed, the shell opens
    without a network; data still needs the server.
  </p>
{/if}

<style>
  dl {
    margin: 0;
    display: grid;
    gap: var(--sp-1);
  }

  dt {
    color: var(--text-dim);
    font-size: var(--fs-s);
    margin-top: var(--sp-3);
  }

  dd {
    margin: 0;
  }

  .mono {
    font-family: var(--font-mono);
    overflow-wrap: anywhere;
  }

  p {
    color: var(--text-dim);
  }
</style>
