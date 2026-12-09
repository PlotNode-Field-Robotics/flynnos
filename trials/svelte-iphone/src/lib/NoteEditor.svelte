<script lang="ts">
  import { onMount } from "svelte";
  import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
  import { EditorState } from "@codemirror/state";
  import { EditorView, drawSelection, keymap } from "@codemirror/view";

  type Props = { initial: string };
  let { initial }: Props = $props();

  let host: HTMLDivElement;
  let length = $state(0);

  onMount(() => {
    // CodeMirror injects its styles with a <style> element when it lives in the document,
    // which `style-src 'self'` blocks. In a shadow root it uses a constructed stylesheet
    // (adoptedStyleSheets), which CSP allows. So the editor gets its own shadow root.
    const shadow = host.attachShadow({ mode: "open" });
    const mount = document.createElement("div");
    shadow.append(mount);

    const view = new EditorView({
      parent: mount,
      root: shadow,
      state: EditorState.create({
        doc: initial,
        extensions: [
          history(),
          drawSelection(),
          EditorView.lineWrapping,
          keymap.of([...defaultKeymap, ...historyKeymap]),
          EditorView.contentAttributes.of({ "aria-label": "Note", "aria-multiline": "true" }),
          EditorView.updateListener.of((u) => {
            if (u.docChanged) length = u.state.doc.length;
          }),
          EditorView.theme({
            "&": { color: "var(--text)", backgroundColor: "var(--panel)", fontSize: "16px", minHeight: "160px" },
            ".cm-content": { padding: "12px", fontFamily: "ui-monospace, Menlo, Consolas, monospace" },
            "&.cm-focused": { outline: "3px solid var(--accent)" },
            ".cm-cursor": { borderLeftColor: "var(--text)" },
          }),
        ],
      }),
    });
    length = view.state.doc.length;
    return () => view.destroy();
  });
</script>

<div class="note">
  <div bind:this={host} class="host" data-testid="note-host"></div>
  <p class="count" data-testid="note-length">{length} characters</p>
</div>

<style>
  .note {
    display: grid;
    gap: 6px;
    width: 100%;
  }
  .host {
    border: 1px solid var(--line);
    border-radius: 12px;
    overflow: hidden;
  }
  .count {
    margin: 0;
    color: var(--muted);
    font-size: 0.85rem;
  }
</style>
