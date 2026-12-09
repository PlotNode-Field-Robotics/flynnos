<script lang="ts">
  import * as pdfjs from "pdfjs-dist";
  import type { PDFDocumentProxy, RenderTask } from "pdfjs-dist";
  import workerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";

  type Props = { src: string; fontsUrl: string };
  let { src, fontsUrl }: Props = $props();

  // The worker is a same-origin module worker, allowed by worker-src 'self'.
  // No eval and no WebAssembly: see csp.mjs for why that is enough.
  pdfjs.GlobalWorkerOptions.workerSrc = workerUrl;

  let wrap = $state<HTMLDivElement>();
  let canvas = $state<HTMLCanvasElement>();
  let doc = $state.raw<PDFDocumentProxy | null>(null);
  let pageNum = $state(1);
  let status = $state<"loading" | "ready" | "error">("loading");
  let message = $state("");

  const numPages = $derived(doc?.numPages ?? 0);

  // pdf.js refuses a second render() on a canvas whose previous render (even a cancelled
  // one) has not settled. Each render waits for the one before it to finish.
  let lastRender: Promise<unknown> = Promise.resolve();

  $effect(() => {
    const task = pdfjs.getDocument({ url: src, useWasm: false, disableFontFace: true, standardFontDataUrl: fontsUrl });
    task.promise.then(
      (d) => {
        doc = d;
      },
      (err: unknown) => {
        status = "error";
        message = String(err);
      },
    );
    return () => {
      void task.destroy();
    };
  });

  $effect(() => {
    const d = doc;
    const c = canvas;
    const w = wrap;
    const n = pageNum;
    if (!d || !c || !w) return;
    let cancelled = false;
    let task: RenderTask | null = null;
    const before = lastRender;
    void (async () => {
      try {
        await before;
        if (cancelled) return;
        const page = await d.getPage(n);
        if (cancelled) return;
        const base = page.getViewport({ scale: 1 });
        const cssWidth = Math.max(160, w.clientWidth);
        const scale = cssWidth / base.width;
        const dpr = Math.min(window.devicePixelRatio || 1, 3);
        const viewport = page.getViewport({ scale: scale * dpr });
        c.width = Math.floor(viewport.width);
        c.height = Math.floor(viewport.height);
        c.style.width = `${cssWidth}px`;
        c.style.height = `${Math.floor(viewport.height / dpr)}px`;
        task = page.render({ canvas: c, viewport });
        lastRender = task.promise.catch(() => undefined);
        await task.promise;
        if (!cancelled) status = "ready";
      } catch (err) {
        if (!cancelled && (err as { name?: string }).name !== "RenderingCancelledException") {
          status = "error";
          message = String(err);
        }
      }
    })();
    return () => {
      cancelled = true;
      task?.cancel();
    };
  });
</script>

<div class="pdf" bind:this={wrap}>
  <div class="bar">
    <button type="button" onclick={() => (pageNum -= 1)} disabled={pageNum <= 1}>Previous</button>
    <span data-testid="pdf-page">Page {pageNum} of {numPages || "…"}</span>
    <button type="button" onclick={() => (pageNum += 1)} disabled={pageNum >= numPages}>Next</button>
  </div>
  <canvas bind:this={canvas} data-testid="pdf-canvas" data-status={status} aria-label="PDF page {pageNum}"></canvas>
  {#if status === "error"}
    <p role="alert">Could not show the PDF: {message}</p>
  {/if}
</div>

<style>
  .pdf {
    display: grid;
    gap: 10px;
    justify-items: center;
  }
  .bar {
    display: flex;
    gap: 12px;
    align-items: center;
  }
  canvas {
    max-width: 100%;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: #fff;
  }
</style>
