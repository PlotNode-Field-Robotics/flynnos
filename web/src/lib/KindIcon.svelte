<script lang="ts" module>
  // One small line icon per ticket kind (FT-666; the set Flynn approved for
  // FT-542): epic stacked layers, task a checkbox, build a hammer, bug a bug,
  // idea a light bulb, question a speech bubble with a question mark, chore a
  // broom, errand a car, maintenance a wrench, purchase a shopping cart. Drawn
  // here as paths (no icon package, nothing fetched), in currentColor so it
  // takes the text colour around it. A kind this file does not know draws a
  // plain dot, still named by its kind.

  /** A circle as a path, so every shape is one `d`. */
  const ring = (x: number, y: number, r: number) => `M${x - r} ${y}a${r} ${r} 0 1 0 ${2 * r} 0a${r} ${r} 0 1 0 ${-2 * r} 0`;

  export const KIND_PATHS: Record<string, string[]> = {
    epic: ['M12 3 3 7.5l9 4.5 9-4.5z', 'm3 12 9 4.5 9-4.5', 'm3 16.5 9 4.5 9-4.5'],
    task: ['M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z', 'm8 12 3 3 5-6'],
    build: ['M4 4h10l5 3-5 3H4z', 'M9.5 10v9.5a1.5 1.5 0 0 0 3 0V10'],
    bug: [
      'M8 9a4 4 0 0 1 8 0v5a4 4 0 0 1-8 0z',
      'M12 9v9',
      'M9.5 5.5 8 3.5',
      'M14.5 5.5 16 3.5',
      'M8 11H4',
      'M20 11h-4',
      'M8 15.5l-3.5 2',
      'M16 15.5l3.5 2',
    ],
    idea: [
      'M9 15c-.3-1-.9-1.8-1.6-2.5A6 6 0 1 1 18 8c0 1.7-.6 3.3-1.6 4.5-.6.7-1.1 1.5-1.4 2.5',
      'M9 18h6',
      'M10 21.5h4',
    ],
    question: ['M7.9 20A9 9 0 1 0 4 16.1L2 22z', 'M9.2 9a2.9 2.9 0 0 1 5.6 1c0 1.9-2.8 2.6-2.8 2.6', 'M12 16.5h.01'],
    chore: ['M20 4l-7.5 7.5', 'M10 9.5l4.5 4.5', 'M10 9.5 3 15l6 6 5.5-7', 'M6.5 17l2 2', 'M9 14.5l2 2'],
    errand: [
      'M5 17H3a1 1 0 0 1-1-1v-3.5c0-.6.2-1.2.5-1.7L4.6 7.6A2 2 0 0 1 6.3 6.5h8.4a2 2 0 0 1 1.5.7L19 10.5l1.6.5c.8.3 1.4 1 1.4 1.9V16a1 1 0 0 1-1 1h-2',
      'M9 17h6',
      ring(7, 17, 2),
      ring(17, 17, 2),
    ],
    maintenance: [
      'M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.8-3.8a6 6 0 0 1-7.9 7.9l-6.9 6.9a2.1 2.1 0 0 1-3-3l6.9-6.9a6 6 0 0 1 7.9-7.9z',
    ],
    purchase: ['M2 3h2.5l2.6 11.4a2 2 0 0 0 2 1.6h8.8a2 2 0 0 0 1.9-1.5L21.5 7H5.4', ring(9, 20, 1.3), ring(18, 20, 1.3)],
  };

  /** The ticket kinds in the order they are offered (FT-667): epic first, then the work kinds. */
  export const TICKET_KINDS = ['epic', 'task', 'build', 'bug', 'idea', 'question', 'chore', 'errand', 'maintenance', 'purchase'];

  /** A kind as a word: `maintenance` reads "Maintenance". */
  export function kindWord(kind: string): string {
    return kind === '' ? '' : kind.charAt(0).toUpperCase() + kind.slice(1).replace(/_/g, ' ');
  }
</script>

<script lang="ts">
  let {
    kind,
    size = 16,
    decorative = false,
  }: {
    /** The ticket kind (`task`, `bug`...). */
    kind: string;
    /** Width and height in px. */
    size?: number;
    /** True when the kind's word is already beside it: hidden from screen readers, no hover title. */
    decorative?: boolean;
  } = $props();

  const word = $derived(kindWord(kind) || 'Unknown kind');
  const paths = $derived(KIND_PATHS[kind]);
</script>

<svg
  class="kind-icon"
  viewBox="0 0 24 24"
  width={size}
  height={size}
  fill="none"
  stroke="currentColor"
  stroke-width="2"
  stroke-linecap="round"
  stroke-linejoin="round"
  role={decorative ? undefined : 'img'}
  aria-label={decorative ? undefined : word}
  aria-hidden={decorative ? 'true' : undefined}
  focusable="false"
  data-kind-icon={kind}
>
  {#if !decorative}<title>{word}</title>{/if}
  {#if paths}
    {#each paths as d, n (n)}<path {d} />{/each}
  {:else}
    <circle cx="12" cy="12" r="4" fill="currentColor" stroke="none" />
  {/if}
</svg>

<style>
  .kind-icon {
    flex: none;
    vertical-align: -0.15em;
  }
</style>
