<script lang="ts">
  // The buttons of one waiting item (FT-2022). No confirm boxes: a tap acts,
  // and an Undo follows. Answering a question is Flynn's own act (RL-56), so
  // it goes through the same passkey check as on the question's page.
  import { acts, markDone, notNow } from './noticeActions.svelte';
  import { dayIn, MAX_PUT_OFF_DAYS } from './noticeDays';
  import { reloadLight } from './light.svelte';
  import { answerQuestion, MAX_ANSWER, sayAnswer } from './questionAnswer';
  import { itemHref, openItem } from './router.svelte';
  import type { NeedsRow } from './types';

  let { row, onopen }: { row: NeedsRow; onopen: () => void } = $props();

  let panel = $state<'' | 'later' | 'answer'>('');
  let words = $state('');
  /** The choice he picked, by place in the list; sent only by the Send button. */
  let picked = $state<number | null>(null);
  // a pick is a place in the list, so it does not outlive a changed item
  const version = $derived(row.v);
  $effect(() => {
    void version;
    picked = null;
  });
  const answerText = $derived(picked !== null ? (row.choices?.[picked] ?? '') : words);
  /** The furthest day an item can be put off to, so nothing drops out of sight for long. */
  const lastDay = dayIn(MAX_PUT_OFF_DAYS);
  let day = $state('');
  let answering = $state(false);
  let said = $state('');
  const busy = $derived(!!acts.busy[row.id] || answering);
  /** A question is answered, never marked done; nor is a ticket that waits on one. */
  const toAnswer = $derived(row.asked || row.kind === 'question');

  async function answer(text: string) {
    if (!row.v || !text.trim()) return;
    answering = true;
    said = '';
    try {
      await answerQuestion(row.id, row.v, text);
      said = 'Answered.';
      panel = '';
    } catch (e) {
      said = sayAnswer(e);
    } finally {
      answering = false;
      void reloadLight();
    }
  }

  function open(e: MouseEvent) {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    openItem(e, row.id);
    onopen();
  }

  const toggle = (p: 'later' | 'answer') => (panel = panel === p ? '' : p);
</script>

<div class="acts" role="group" aria-label={`Actions for ${row.id}`}>
  {#if toAnswer}
    <button type="button" class="btn btn-primary" disabled={busy} aria-expanded={panel === 'answer'} onclick={() => toggle('answer')}>Answer</button>
  {:else if !row.question}
    <button type="button" class="btn btn-primary" disabled={busy} onclick={() => markDone(row)}>Done</button>
  {/if}
  <button type="button" class="btn" disabled={busy} aria-expanded={panel === 'later'} onclick={() => toggle('later')}>Not now</button>
  <a class="btn btn-quiet" href={itemHref(row.id)} onclick={open}>Open</a>
</div>

{#if panel === 'later'}
  <div class="acts">
    <button type="button" class="btn" disabled={busy} onclick={() => notNow(row, dayIn(1))}>Tomorrow</button>
    <button type="button" class="btn" disabled={busy} onclick={() => notNow(row, dayIn(7))}>Next week</button>
    <input type="date" aria-label="Put off until" min={dayIn(1)} max={lastDay} bind:value={day} />
    <button type="button" class="btn" disabled={busy || day < dayIn(1) || day > lastDay} onclick={() => notNow(row, day)}>Until then</button>
  </div>
{:else if panel === 'answer'}
  <div class="answer">
    {#each row.choices ?? [] as c, i (i)}
      <button type="button" class="btn choice" disabled={busy} aria-pressed={picked === i} onclick={() => (picked = i)}>{c}</button>
    {/each}
    <textarea rows="2" maxlength={MAX_ANSWER} aria-label="Your answer" placeholder="Or in your own words" bind:value={words} oninput={() => (picked = null)}></textarea>
    {#if answerText.trim()}<p class="said" data-testid="answer-shown">Your answer: {answerText}</p>{/if}
    <button type="button" class="btn btn-primary" disabled={busy || !answerText.trim()} onclick={() => answer(answerText)}>Send answer</button>
  </div>
{/if}
{#if said}<p class="said" role="status">{said}</p>{/if}

<style>
  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
    padding: 0 var(--sp-2) var(--sp-3);
  }

  .acts :global(.btn),
  .answer .btn {
    min-height: 44px;
  }

  .answer {
    display: flex;
    flex-direction: column;
    align-items: stretch;
    gap: var(--sp-2);
    padding: 0 var(--sp-2) var(--sp-3);
  }

  .choice {
    white-space: normal;
    text-align: left;
  }

  .choice[aria-pressed='true'] {
    border-color: var(--live);
  }

  .said {
    padding: 0 var(--sp-2);
    color: var(--text-dim);
    font-size: var(--fs-s);
  }
</style>
