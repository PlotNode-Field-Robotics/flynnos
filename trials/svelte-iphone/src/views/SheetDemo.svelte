<script lang="ts">
  import BottomSheet from "../lib/BottomSheet.svelte";
  import { router } from "../lib/router.svelte";

  // The sheet's open state lives in the URL: Back closes it, a reload reopens it.
  const open = $derived(router.param("sheet") === "1");
  const items = Array.from({ length: 24 }, (_, i) => `Synthetic item ${i + 1}`);
</script>

<section>
  <h2>Bottom sheet</h2>
  <p>
    Open it, then drag the handle down (or flick it) to dismiss. Escape and the Close button also work, and
    Back closes it.
  </p>
  <button type="button" class="primary" onclick={() => router.go({ sheet: "1" }, false, "sheet")}>Open sheet</button>
</section>

<BottomSheet
  {open}
  title="Synthetic sheet"
  onopenchange={(next) => (next ? router.go({ sheet: "1" }, false, "sheet") : router.close({ sheet: null }, "sheet"))}
>
  <ul>
    {#each items as item (item)}
      <li>{item}</li>
    {/each}
  </ul>
</BottomSheet>

<style>
  section {
    display: grid;
    gap: 12px;
    justify-items: start;
  }
  ul {
    margin: 0;
    padding-left: 20px;
    display: grid;
    gap: 10px;
  }
</style>
