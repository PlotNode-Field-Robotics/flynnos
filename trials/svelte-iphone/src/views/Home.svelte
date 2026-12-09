<script lang="ts">
  import { diag } from "../lib/diag.svelte";
  import { router, navClick, VIEWS, VIEW_LABELS } from "../lib/router.svelte";

  const blurbs = {
    home: "",
    sheet: "Bottom sheet with drag-to-dismiss",
    board: "Drag-and-drop columns, touch and keyboard",
    tickets: "5,000 virtualised rows, command palette",
    parts: "Dialog, menu, tabs, combobox, focus (Bits UI)",
    docs: "PDF.js page and CodeMirror note, lazy-loaded",
  } as const;
</script>

<section>
  <h2>What to try</h2>
  <ul class="cards">
    {#each VIEWS.filter((v) => v !== "home") as v (v)}
      <li>
        <a href={router.href({ v })} onclick={(e) => navClick(e, v)}>
          <strong>{VIEW_LABELS[v]}</strong>
          <span>{blurbs[v]}</span>
        </a>
      </li>
    {/each}
  </ul>

  <h2>Diagnostics</h2>
  <dl class="diag">
    <dt>CSP violations</dt>
    <dd data-testid="csp-count">{diag.violations}</dd>
    <dt>Last violation</dt>
    <dd>{diag.last || "none"}</dd>
    <dt>First screen</dt>
    <dd data-testid="first-screen">{diag.firstScreenMs === null ? "measuring" : `${diag.firstScreenMs} ms`}</dd>
  </dl>
  <p class="note">All data in this trial is synthetic. Open the command palette with the Search button or Ctrl/Cmd+K.</p>
</section>

<style>
  section {
    display: grid;
    gap: 12px;
  }
  .cards {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 10px;
  }
  .cards a {
    display: grid;
    gap: 2px;
    padding: 14px 16px;
    border-radius: var(--radius);
    background: var(--panel);
    border: 1px solid var(--line);
    color: inherit;
    text-decoration: none;
  }
  .cards span {
    color: var(--muted);
    font-size: 0.9rem;
  }
  .diag {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 6px 16px;
    margin: 0;
  }
  dt {
    color: var(--muted);
  }
  dd {
    margin: 0;
  }
  .note {
    color: var(--muted);
    font-size: 0.9rem;
  }
</style>
