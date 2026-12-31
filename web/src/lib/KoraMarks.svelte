<script lang="ts">
  // One alert, marked by the signed-in person with one tap. The mark goes to
  // POST /api/v1/kora/score, which only a signed-in person can reach, so it
  // is stored as his and not as an agent's. Nothing on any device changes.
  import { markRow, unmarkRow, type Verdict, type WouldHave } from './kora';

  let { row, reload }: { row: WouldHave; reload: () => Promise<void> } = $props();

  const CHOICES: { verdict: Verdict; label: string }[] = [
    { verdict: 'agreed', label: 'Right' },
    { verdict: 'wrong', label: 'Wrong' },
    { verdict: 'noise', label: 'Not worth telling me' },
  ];

  let busy = $state(false);
  let failed = $state(false);

  // an agent's mark is not shown as chosen: the buttons are his
  const mine = $derived(row.score?.who === 'flynn' ? row.score.verdict : null);

  async function send(what: () => Promise<unknown>) {
    if (busy) return;
    busy = true;
    failed = false;
    try {
      await what();
    } catch {
      failed = true;
    }
    await reload();
    busy = false;
  }
</script>

<div class="marks" role="group" aria-label={`Your mark: ${row.issue}`}>
  {#each CHOICES as c (c.verdict)}
    <button
      class="btn"
      type="button"
      aria-pressed={mine === c.verdict}
      aria-disabled={busy}
      onclick={() => void send(() => markRow(row, c.verdict))}>{c.label}</button
    >
  {/each}
  {#if mine}
    <button class="btn" type="button" aria-disabled={busy} onclick={() => void send(() => unmarkRow(row))}>Undo</button>
  {/if}
  {#if failed}<span role="alert">That did not work. Try again.</span>{/if}
</div>

<style>
  .marks {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  .btn {
    min-height: 44px;
  }

  .btn[aria-pressed='true'] {
    border-color: currentColor;
    font-weight: 700;
    text-decoration: underline;
  }
</style>
