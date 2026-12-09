// Our own small router. All view state lives in the query string, so a reload, a
// shared link and the browser Back button all restore the same screen.
// Uses the History API (works in every browser we care about, including iOS standalone).

export const VIEWS = ["home", "sheet", "board", "tickets", "parts", "docs"] as const;
export type ViewId = (typeof VIEWS)[number];

export const VIEW_LABELS: Record<ViewId, string> = {
  home: "Home",
  sheet: "Sheet",
  board: "Board",
  tickets: "Tickets",
  parts: "Parts",
  docs: "Docs",
};

export type Patch = Record<string, string | null | undefined>;

class Router {
  search = $state(typeof location === "undefined" ? "" : location.search);

  constructor() {
    if (typeof window !== "undefined") {
      window.addEventListener("popstate", () => {
        this.search = location.search;
      });
    }
  }

  get view(): ViewId {
    const v = this.param("v");
    return (VIEWS as readonly string[]).includes(v ?? "") ? (v as ViewId) : "home";
  }

  param(key: string): string | null {
    return new URLSearchParams(this.search).get(key);
  }

  /** The query string that results from applying a patch (null or "" removes a key). */
  private apply(patch: Patch): string {
    const params: Record<string, string> = Object.fromEntries(new URLSearchParams(this.search));
    for (const [k, v] of Object.entries(patch)) {
      if (v === null || v === undefined || v === "") delete params[k];
      else params[k] = v;
    }
    const s = new URLSearchParams(params).toString();
    return s ? `?${s}` : "";
  }

  href(patch: Patch): string {
    return `${location.pathname}${this.apply(patch)}`;
  }

  /**
   * Change view state. `replace` avoids a history entry (typing in a filter, say).
   * `tag` marks the entry an overlay (sheet, palette) opened, so `close` can undo exactly it.
   */
  go(patch: Patch, replace = false, tag?: string): void {
    const next = this.apply(patch);
    if (next === this.search && !tag) return;
    const url = `${location.pathname}${next}`;
    const state = tag ? { tag } : null;
    if (replace) history.replaceState(state, "", url);
    else history.pushState(state, "", url);
    this.search = next;
  }

  /** True when the current history entry was pushed by opening this overlay. */
  openedBy(tag: string): boolean {
    return (history.state as { tag?: string } | null)?.tag === tag;
  }

  /**
   * Close an overlay. If its open pushed the current entry, go Back so history has no
   * stale "open" entry for Back to reopen; otherwise (deep link, reload) replace in place.
   */
  close(patch: Patch, tag: string): void {
    if (this.openedBy(tag)) history.back();
    else this.go(patch, true);
  }

  /** Go to a view, dropping the other view's state. */
  goView(view: ViewId, replace = false): void {
    const url = view === "home" ? "" : `?v=${view}`;
    if (url === this.search) return;
    const to = `${location.pathname}${url}`;
    if (replace) history.replaceState(null, "", to);
    else history.pushState(null, "", to);
    this.search = url;
  }
}

export const router = new Router();

/** Click handler for in-app links: plain left clicks route, everything else is left to the browser. */
export function navClick(e: MouseEvent, view: ViewId): void {
  if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  router.goView(view);
}
