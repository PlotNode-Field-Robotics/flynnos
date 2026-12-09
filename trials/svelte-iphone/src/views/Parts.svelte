<script lang="ts">
  import { Combobox, Dialog, DropdownMenu, Tabs } from "bits-ui";
  import { router } from "../lib/router.svelte";

  const tab = $derived(router.param("tab") ?? "one");

  let dialogOpen = $state(false);
  let menuPick = $state("none yet");
  let draft = $state("");

  const places = ["Shed", "Garage", "Loft", "Cellar", "Yard", "Workshop", "Pantry", "Greenhouse"];
  let place = $state("");
  let typed = $state("");
  let comboInput = $state<HTMLInputElement | null>(null);
  const shown = $derived(places.filter((p) => p.toLowerCase().includes(typed.trim().toLowerCase())));
</script>

<section>
  <h2>Parts (Bits UI)</h2>

  <div class="block">
    <h3>Dialog</h3>
    <button type="button" onclick={() => (dialogOpen = true)}>Open dialog</button>
    <Dialog.Root bind:open={dialogOpen}>
      <Dialog.Portal>
        <Dialog.Overlay class="dlg-overlay" />
        <Dialog.Content class="dlg" data-testid="dialog">
          <Dialog.Title class="dlg-title">Rename the thing</Dialog.Title>
          <Dialog.Description class="dlg-desc">
            Focus is trapped in here, Escape closes, and focus returns to the button that opened it.
          </Dialog.Description>
          <label class="field">
            <span>Name</span>
            <input bind:value={draft} placeholder="Synthetic name" />
          </label>
          <div class="actions">
            <Dialog.Close class="primary-btn">Save</Dialog.Close>
            <Dialog.Close>Cancel</Dialog.Close>
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  </div>

  <div class="block">
    <h3>Menu</h3>
    <DropdownMenu.Root>
      <DropdownMenu.Trigger>Actions menu</DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content class="menu" sideOffset={6} data-testid="menu">
          {#each ["Duplicate", "Archive", "Share"] as item (item)}
            <DropdownMenu.Item class="menu-item" onSelect={() => (menuPick = item)}>{item}</DropdownMenu.Item>
          {/each}
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
    <p>Last pick: <strong data-testid="menu-pick">{menuPick}</strong></p>
  </div>

  <div class="block">
    <h3>Tabs</h3>
    <Tabs.Root value={tab} onValueChange={(v) => router.go({ tab: v }, true)}>
      <Tabs.List class="tabs" aria-label="Sections">
        <Tabs.Trigger value="one" class="tab">One</Tabs.Trigger>
        <Tabs.Trigger value="two" class="tab">Two</Tabs.Trigger>
        <Tabs.Trigger value="three" class="tab">Three</Tabs.Trigger>
      </Tabs.List>
      <Tabs.Content value="one" class="panel">First panel</Tabs.Content>
      <Tabs.Content value="two" class="panel">Second panel</Tabs.Content>
      <Tabs.Content value="three" class="panel">Third panel</Tabs.Content>
    </Tabs.Root>
  </div>

  <div class="block">
    <h3>Combobox</h3>
    <Combobox.Root
      type="single"
      bind:value={place}
      items={places.map((p) => ({ value: p, label: p }))}
      onOpenChange={(o) => {
        // Bits UI's inputValue is read-only from outside, so on close put the DOM text right
        // ourselves: the chosen option, or empty when nothing was chosen.
        typed = "";
        if (!o) setTimeout(() => comboInput && (comboInput.value = place), 0); // after a pick has landed
      }}
    >
      <div class="combo">
        <Combobox.Input
          class="combo-input"
          placeholder="Pick a place"
          aria-label="Place"
          bind:ref={comboInput}
          oninput={(e) => (typed = e.currentTarget.value)}
        />
        <Combobox.Trigger class="combo-trigger" aria-label="Show places">▾</Combobox.Trigger>
      </div>
      <Combobox.Portal>
        <Combobox.Content class="menu" sideOffset={6} data-testid="combo-list">
          {#each shown as p (p)}
            <Combobox.Item class="menu-item" value={p} label={p}>{p}</Combobox.Item>
          {:else}
            <span class="menu-item">No match</span>
          {/each}
        </Combobox.Content>
      </Combobox.Portal>
    </Combobox.Root>
    <p>Chosen: <strong data-testid="combo-value">{place || "nothing"}</strong></p>
  </div>
</section>

<style>
  section {
    display: grid;
    gap: 14px;
  }
  .block {
    display: grid;
    gap: 8px;
    justify-items: start;
    padding: 14px;
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: var(--radius);
  }
  p {
    margin: 0;
  }
  .field {
    display: grid;
    gap: 4px;
  }
  .actions {
    display: flex;
    gap: 8px;
  }
  .combo {
    display: flex;
    gap: 6px;
  }
  :global(.dlg-overlay) {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 0.5);
    z-index: 50;
  }
  :global(.dlg) {
    position: fixed;
    z-index: 51;
    left: 50%;
    top: 50%;
    transform: translate(-50%, -50%);
    width: min(420px, calc(100vw - 32px));
    display: grid;
    gap: 12px;
    padding: 18px;
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 16px;
  }
  :global(.dlg-title) {
    font-size: 1.1rem;
    font-weight: 700;
  }
  :global(.dlg-desc) {
    color: var(--muted);
  }
  :global(.primary-btn) {
    background: var(--accent);
    color: var(--accent-ink);
  }
  :global(.menu) {
    z-index: 80;
    min-width: 180px;
    padding: 6px;
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 12px;
    box-shadow: 0 8px 24px rgb(0 0 0 / 0.35);
  }
  :global(.menu-item) {
    display: flex;
    align-items: center;
    min-height: 44px;
    padding: 0 12px;
    border-radius: 8px;
    cursor: pointer;
  }
  :global(.menu-item[data-highlighted]) {
    background: var(--accent);
    color: var(--accent-ink);
  }
  :global(.tabs) {
    display: flex;
    gap: 4px;
    border-bottom: 1px solid var(--line);
  }
  :global(.tab) {
    border: 0;
    border-bottom: 3px solid transparent;
    border-radius: 0;
    background: transparent;
  }
  :global(.tab[data-state="active"]) {
    border-bottom-color: var(--accent);
    color: var(--accent);
  }
  :global(.panel) {
    padding: 12px 4px;
  }
  :global(.combo-input) {
    min-width: 0;
  }
</style>
