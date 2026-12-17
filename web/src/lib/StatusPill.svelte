<script lang="ts">
  // The status of a connected or found item as a word pill (FT-673), coloured
  // by its group; "Closed" when only that is known, nothing when neither is.
  import { codeWord, TONE } from './ticketEdit';
  import { statusGroup } from './tickets';

  let { kind = '', status, closed = false }: { kind?: string; status: string | null | undefined; closed?: boolean } = $props();

  const tone = $derived((status ? (statusGroup(kind, status) ?? TONE[status]) : null) ?? (closed ? 'done' : 'todo'));
</script>

{#if status || closed}
  <span class="st" data-testid="link-status" data-tone={tone} data-code={status ?? 'closed'}>{status ? codeWord(status) : 'Closed'}</span>
{/if}

<style>
  .st {
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    font-weight: 500;
    border: 1px solid var(--line-strong);
    border-radius: 5px;
    padding: 1px 6px;
    white-space: nowrap;
  }

  .st[data-tone='backlog'],
  .st[data-tone='canceled'] {
    color: var(--text-faint);
  }

  .st[data-tone='active'] {
    color: var(--live);
    border-color: color-mix(in srgb, var(--live) 45%, transparent);
  }

  .st[data-tone='waiting'] {
    color: var(--needs);
    border-color: color-mix(in srgb, var(--needs) 45%, transparent);
  }

  .st[data-tone='done'] {
    color: var(--up);
    border-color: color-mix(in srgb, var(--up) 40%, transparent);
  }
</style>
