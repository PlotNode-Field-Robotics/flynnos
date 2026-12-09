<script lang="ts">
  import { tick } from "svelte";
  import { COLUMN_IDS, COLUMN_TITLES, initialBoard, type Card, type ColId } from "../lib/data";

  // Our own drag and drop on pointer events (touch and mouse) plus a keyboard model:
  // Space grabs, arrows move, Space drops, Escape cancels. A live region says what happened.

  let cols = $state<Record<ColId, Card[]>>(initialBoard());
  let live = $state("");

  type Grab = { id: string; col: ColId; index: number };
  let grabbed = $state<Grab | null>(null);

  type Drag = { id: string; title: string; x: number; y: number; w: number; offX: number; offY: number };
  let drag = $state<Drag | null>(null);
  let target = $state<{ col: ColId; index: number } | null>(null);
  const dragLoc = $derived(drag ? locate(drag.id) : null);

  function locate(id: string): { col: ColId; index: number } {
    for (const col of COLUMN_IDS) {
      const index = cols[col].findIndex((c) => c.id === id);
      if (index >= 0) return { col, index };
    }
    throw new Error(`unknown card ${id}`);
  }

  function place(id: string, col: ColId, index: number) {
    const from = locate(id);
    const [card] = cols[from.col].splice(from.index, 1);
    if (!card) return;
    cols[col].splice(Math.min(index, cols[col].length), 0, card);
  }

  async function refocus(id: string) {
    await tick();
    document.getElementById(`card-${id}`)?.focus();
  }

  function where(id: string): string {
    const { col, index } = locate(id);
    return `position ${index + 1} of ${cols[col].length} in ${COLUMN_TITLES[col]}`;
  }

  function onKey(e: KeyboardEvent, card: Card) {
    if (e.key === " " || e.key === "Enter") {
      e.preventDefault();
      if (!grabbed) {
        const { col, index } = locate(card.id);
        grabbed = { id: card.id, col, index };
        live = `Grabbed ${card.title}, ${where(card.id)}. Arrow keys move it, Space drops it, Escape cancels.`;
      } else {
        live = `Dropped ${card.title}, ${where(card.id)}.`;
        grabbed = null;
      }
      return;
    }
    if (!grabbed) return;
    if (e.key === "Escape") {
      e.preventDefault();
      place(card.id, grabbed.col, grabbed.index);
      live = `Cancelled. ${card.title} is back at ${where(card.id)}.`;
      grabbed = null;
      void refocus(card.id);
      return;
    }
    const { col, index } = locate(card.id);
    const colIdx = COLUMN_IDS.indexOf(col);
    let next: { col: ColId; index: number } | null = null;
    if (e.key === "ArrowUp" && index > 0) next = { col, index: index - 1 };
    else if (e.key === "ArrowDown" && index < cols[col].length - 1) next = { col, index: index + 1 };
    else if (e.key === "ArrowLeft" && colIdx > 0) next = { col: COLUMN_IDS[colIdx - 1] as ColId, index };
    else if (e.key === "ArrowRight" && colIdx < COLUMN_IDS.length - 1)
      next = { col: COLUMN_IDS[colIdx + 1] as ColId, index };
    if (!next) return;
    e.preventDefault();
    place(card.id, next.col, next.index);
    live = `${card.title} moved to ${where(card.id)}.`;
    void refocus(card.id);
  }

  // Leaving a grabbed card drops it where it is. Moving a card re-creates its button and
  // refocuses it, so wait a tick and only drop if focus really went elsewhere.
  function onBlur(card: Card) {
    if (grabbed?.id !== card.id) return;
    setTimeout(() => {
      if (grabbed?.id === card.id && document.activeElement?.id !== `card-${card.id}`) {
        live = `Dropped ${card.title}, ${where(card.id)}.`;
        grabbed = null;
      }
    }, 0);
  }

  // ---- pointer drag from the grip handle ----
  function dropTarget(x: number, y: number, draggedId: string): { col: ColId; index: number } | null {
    const list = document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-col]");
    if (!list) return null;
    const col = list.dataset.col as ColId;
    let index = 0;
    for (const el of list.querySelectorAll<HTMLElement>("[data-card]")) {
      if (el.dataset.card === draggedId) continue;
      const r = el.getBoundingClientRect();
      if (y > r.top + r.height / 2) index += 1;
    }
    return { col, index };
  }

  function down(e: PointerEvent, card: Card) {
    if (e.pointerType === "mouse" && e.button !== 0) return;
    const handle = e.currentTarget as HTMLElement;
    const li = handle.closest<HTMLElement>("[data-card]");
    if (!li) return;
    const r = li.getBoundingClientRect();
    handle.setPointerCapture(e.pointerId);
    drag = { id: card.id, title: card.title, x: r.left, y: r.top, w: r.width, offX: e.clientX - r.left, offY: e.clientY - r.top };
    target = dropTarget(e.clientX, e.clientY, card.id);
  }

  function move(e: PointerEvent) {
    if (!drag) return;
    drag.x = e.clientX - drag.offX;
    drag.y = e.clientY - drag.offY;
    target = dropTarget(e.clientX, e.clientY, drag.id);
  }

  function up(e: PointerEvent) {
    if (!drag) return;
    if (target && e.type === "pointerup") {
      place(drag.id, target.col, target.index);
      live = `Dropped ${drag.title}, ${where(drag.id)}.`;
    }
    drag = null;
    target = null;
  }
</script>

<section>
  <h2>Board</h2>
  <p class="hint">Drag by the grip, or focus a card and press Space, then arrow keys.</p>
  <div class="board">
    {#each COLUMN_IDS as col (col)}
      <div class="col">
        <h3 id="col-{col}">{COLUMN_TITLES[col]} <span class="count">{cols[col].length}</span></h3>
        <ul aria-labelledby="col-{col}" data-col={col}>
          {#each cols[col] as card, i (card.id)}
            {@const slot = i - (dragLoc && dragLoc.col === col && dragLoc.index < i ? 1 : 0)}
            {#if target && target.col === col && target.index === slot}
              <li class="drop" aria-hidden="true"></li>
            {/if}
            <li data-card={card.id} class:lifted={drag?.id === card.id}>
              <button
                type="button"
                class="card"
                id="card-{card.id}"
                aria-pressed={grabbed?.id === card.id}
                aria-roledescription="draggable card"
                onkeydown={(e) => onKey(e, card)}
                onblur={() => onBlur(card)}
              >
                {card.title}
              </button>
              <span
                class="grip"
                role="presentation"
                data-testid="grip-{card.id}"
                onpointerdown={(e) => down(e, card)}
                onpointermove={move}
                onpointerup={up}
                onpointercancel={up}>⋮⋮</span
              >
            </li>
          {/each}
          {#if target && target.col === col && target.index >= cols[col].length - (dragLoc && dragLoc.col === col ? 1 : 0)}
            <li class="drop" aria-hidden="true"></li>
          {/if}
        </ul>
      </div>
    {/each}
  </div>
  <p class="visually-hidden" role="status" aria-live="assertive" data-testid="board-live">{live}</p>
</section>

{#if drag}
  <div class="ghost" style:left="{drag.x}px" style:top="{drag.y}px" style:width="{drag.w}px" aria-hidden="true">
    {drag.title}
  </div>
{/if}

<style>
  section {
    display: grid;
    gap: 12px;
  }
  .hint {
    margin: 0;
    color: var(--muted);
    font-size: 0.9rem;
  }
  .board {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 10px;
    align-items: start;
  }
  .col {
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    padding: 10px;
    min-height: 220px;
  }
  h3 {
    font-size: 0.9rem;
    margin-bottom: 8px;
  }
  .count {
    color: var(--muted);
    font-weight: 400;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 8px;
    min-height: 160px;
    align-content: start;
  }
  li[data-card] {
    display: flex;
    align-items: stretch;
    background: var(--panel-2);
    border: 1px solid var(--line);
    border-radius: 12px;
    min-height: 48px;
  }
  li.lifted {
    opacity: 0.35;
  }
  .card {
    flex: 1;
    min-width: 0;
    text-align: left;
    border: 0;
    background: transparent;
    padding: 0 8px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .card[aria-pressed="true"] {
    outline: 3px solid var(--warn);
    outline-offset: -3px;
  }
  .grip {
    display: grid;
    place-items: center;
    width: 44px; /* touch target */
    color: var(--muted);
    cursor: grab;
    touch-action: none; /* only the grip captures touch; the page still scrolls elsewhere */
    user-select: none;
    -webkit-user-select: none;
  }
  .drop {
    height: 4px;
    border-radius: 2px;
    background: var(--accent);
  }
  .ghost {
    position: fixed;
    z-index: 60;
    pointer-events: none;
    padding: 12px;
    border-radius: 12px;
    background: var(--accent);
    color: var(--accent-ink);
    box-shadow: 0 8px 24px rgb(0 0 0 / 0.4);
  }
</style>
