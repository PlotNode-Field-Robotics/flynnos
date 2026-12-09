<script lang="ts">
  import { Dialog } from "bits-ui";
  import { TICKETS } from "./data";
  import { releaseKeyboard } from "./keyboard-bridge";
  import { router, VIEWS, VIEW_LABELS } from "./router.svelte";

  // Bits UI's Dialog gives the focus trap, Escape and screen-reader semantics. The list is ours:
  // Bits UI's Command renders <div style="display: contents">, an inline style attribute that
  // `style-src 'self'` blocks (found by this trial, see README), so it is not used here.

  type Props = { onclose: () => void };
  let { onclose }: Props = $props();

  type Cmd = { id: string; label: string; group: string; run: () => void };

  let query = $state("");
  let active = $state(0);
  let input = $state<HTMLInputElement>();

  // Focus the real input and drop the iOS keyboard-bridge input (see keyboard-bridge.ts).
  $effect(() => {
    if (!input) return;
    input.focus();
    releaseKeyboard();
  });

  const jumpId = $derived.by(() => {
    const m = /^t-?(\d{1,4})$/i.exec(query.trim());
    if (!m) return null;
    const n = Number(m[1]);
    return n >= 1 && n <= TICKETS.length ? `T-${String(n).padStart(4, "0")}` : null;
  });

  const all = $derived.by((): Cmd[] => {
    const out: Cmd[] = [];
    const q = query.trim();
    if (jumpId) {
      const id = jumpId;
      out.push({
        id: `jump-${id}`,
        label: `Jump to ${id}`,
        group: "Tickets",
        run: () => router.go({ v: "tickets", sel: id, at: id, q: null, palette: null }, true),
      });
    }
    for (const v of VIEWS) {
      out.push({ id: `go-${v}`, label: `Go to ${VIEW_LABELS[v]}`, group: "Go to", run: () => router.goView(v, true) });
    }
    out.push({
      id: "sheet",
      label: "Open bottom sheet",
      group: "Actions",
      run: () => router.go({ v: "sheet", sheet: "1", palette: null }, true, "sheet"),
    });
    // Last, so a typed word that names a screen runs that screen on Enter; filtering is the fallback.
    if (q && !jumpId) {
      out.push({
        id: "filter",
        label: `Filter tickets for \u201c${q}\u201d`,
        group: "Tickets",
        run: () => router.go({ v: "tickets", q, sel: null, at: null, palette: null }, true),
      });
    }
    return out;
  });

  const shown = $derived.by(() => {
    const q = query.trim().toLowerCase();
    return all.filter((c) => c.group === "Tickets" || !q || c.label.toLowerCase().includes(q));
  });

  // Keep the highlighted row inside the list when the list shrinks.
  const current = $derived(Math.min(active, Math.max(0, shown.length - 1)));

  function choose(c: Cmd | undefined) {
    if (!c) return;
    // Every command REPLACES the palette's history entry, so Back never lands on an open palette.
    c.run();
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      active = (current + 1) % Math.max(1, shown.length);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      active = (current - 1 + shown.length) % Math.max(1, shown.length);
    } else if (e.key === "Enter") {
      e.preventDefault();
      choose(shown[current]);
    }
  }
</script>

<Dialog.Root open={true} onOpenChange={(o) => !o && onclose()}>
  <Dialog.Portal>
    <Dialog.Overlay class="pal-overlay" />
    <Dialog.Content class="pal" data-testid="palette">
      <Dialog.Title class="visually-hidden">Command palette</Dialog.Title>
      <input
        class="pal-input"
        role="combobox"
        aria-expanded="true"
        aria-controls="pal-list"
        aria-activedescendant={shown[current] ? `pal-${shown[current].id}` : undefined}
        aria-label="Command"
        placeholder="Type a command or a ticket id (T-0123)"
        autocomplete="off"
        bind:this={input}
        bind:value={query}
        oninput={() => (active = 0)}
        onkeydown={onKey}
      />
      <ul class="pal-list" id="pal-list" role="listbox" aria-label="Commands">
        {#each shown as c, i (c.id)}
          <!-- Keyboard use goes through the combobox input (aria-activedescendant); click is for pointers. -->
          <!-- svelte-ignore a11y_click_events_have_key_events -->
          <li
            id="pal-{c.id}"
            role="option"
            aria-selected={i === current}
            class="pal-item"
            onclick={() => choose(c)}
            onpointerenter={() => (active = i)}
          >
            <span>{c.label}</span>
            <span class="pal-group">{c.group}</span>
          </li>
        {:else}
          <li class="pal-empty">Nothing matches.</li>
        {/each}
      </ul>
    </Dialog.Content>
  </Dialog.Portal>
</Dialog.Root>

<style>
  :global(.pal-overlay) {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 0.5);
    z-index: 70;
  }
  :global(.pal) {
    position: fixed;
    z-index: 71;
    left: 50%;
    top: calc(var(--safe-t) + 12vh);
    transform: translateX(-50%);
    width: min(560px, calc(100vw - 24px));
    max-height: 70dvh;
    display: grid;
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 16px;
    overflow: hidden;
  }
    :global(.pal-input) {
    border-radius: 0;
    border: 0;
    border-bottom: 1px solid var(--line);
    min-height: 52px;
    width: 100%;
  }
  :global(.pal-list) {
    list-style: none;
    margin: 0;
    overflow: auto;
    max-height: 50dvh;
    padding: 6px;
    overscroll-behavior: contain;
  }
  :global(.pal-group) {
    font-size: 0.75rem;
    color: inherit;
    opacity: 0.7;
  }
  :global(.pal-item) {
    display: flex;
    align-items: center;
    justify-content: space-between;
    min-height: 44px;
    padding: 0 10px;
    border-radius: 10px;
    cursor: pointer;
  }
  :global(.pal-item[aria-selected="true"]) {
    background: var(--accent);
    color: var(--accent-ink);
  }
  :global(.pal-empty) {
    padding: 16px;
    color: var(--muted);
  }
</style>
