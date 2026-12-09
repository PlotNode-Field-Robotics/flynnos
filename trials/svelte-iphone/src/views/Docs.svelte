<script lang="ts">
  // Both heavy pieces are separate chunks, fetched only when the button is pressed.
  let showPdf = $state(false);
  let showNote = $state(false);

  const pdfSrc = new URL(`${import.meta.env.BASE_URL}sample.pdf`, location.origin).href;
  const fontsUrl = new URL(`${import.meta.env.BASE_URL}pdf-fonts/`, location.origin).href;
  const initialNote = "A synthetic note.\n\nType here. Undo and redo work (Ctrl or Cmd Z).";
</script>

<section>
  <h2>Docs</h2>

  <div class="block">
    <h3>PDF page (PDF.js)</h3>
    {#if showPdf}
      {#await import("../lib/PdfPage.svelte") then m}
        {@const Pdf = m.default}
        <Pdf src={pdfSrc} {fontsUrl} />
      {:catch err}
        <p role="alert">Could not load the PDF viewer: {String(err)}</p>
      {/await}
    {:else}
      <button type="button" class="primary" onclick={() => (showPdf = true)}>Load PDF viewer</button>
    {/if}
  </div>

  <div class="block">
    <h3>Note (CodeMirror)</h3>
    {#if showNote}
      {#await import("../lib/NoteEditor.svelte") then m}
        {@const Note = m.default}
        <Note initial={initialNote} />
      {:catch err}
        <p role="alert">Could not load the editor: {String(err)}</p>
      {/await}
    {:else}
      <button type="button" class="primary" onclick={() => (showNote = true)}>Load note editor</button>
    {/if}
  </div>
</section>

<style>
  section {
    display: grid;
    gap: 14px;
  }
  .block {
    display: grid;
    gap: 10px;
    justify-items: start;
    padding: 14px;
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: var(--radius);
  }
</style>
