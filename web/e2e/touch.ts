import type { Page } from '@playwright/test';

// The touch-controls check (FT-455). Actions declare themselves in one place
// (web/src/lib/actions.svelte.ts): their shortcut AND where their visible
// touch control is. This file enumerates that list from the running page and
// reports every action that has a shortcut or a declared control but no
// visible, big enough, labelled, uncovered control on screen. A UI gate that
// fails on this fails for a missing control, not for a crash (RL-44 still
// decides what blocks: a crash, a refusal caused by the UI, a CSP violation;
// this check blocks the PR because the pattern in STYLE.md is the rule).

export interface Declared {
  id: string;
  label: string;
  shortcut: string | null;
  touch: 'button' | 'menu' | 'palette' | 'extra' | null;
  /** With `menu`: the menu entry whose screen holds the button. */
  via: string | null;
  enabled: boolean;
}

export interface Probe {
  found: boolean;
  width: number;
  height: number;
  name: string;
  /** The control is not hidden under another element at its centre. */
  reachable: boolean;
}

export const MIN_TARGET = 44;

/** The key `probe` is asked for: an action's own control, or (`menu:<key>`) a menu entry. */
export const menuKey = (key: string) => `menu:${key}`;

/**
 * The pure rule: what is wrong with these actions, given what the page shows.
 * `probe(id)` finds `[data-action="<id>"]`; `probe(menuKey(k))` finds the menu
 * entry `[data-menu="<k>"]` (the menu is open while probing, the drawer on a
 * phone). A `menu` action with `via` is checked here for its entry; the
 * button on that entry's screen is checked by touch.phone.spec.ts.
 */
export function findProblems(
  declared: Declared[],
  probe: (id: string) => Probe,
  palette: { buttonVisible: boolean; lists: (id: string) => boolean },
): string[] {
  const out: string[] = [];
  for (const a of declared) {
    if (!a.enabled) continue;
    if (a.touch === null) {
      out.push(`${a.id}: has a shortcut${a.shortcut ? ` (${a.shortcut})` : ''} and no touch control declared`);
      continue;
    }
    if (a.touch === 'palette') {
      if (!palette.buttonVisible) out.push(`${a.id}: lives in the palette, but the Commands button is not visible`);
      else if (!palette.lists(a.id)) out.push(`${a.id}: lives in the palette, but the palette does not list it`);
      continue;
    }
    if (a.touch === 'extra') {
      const only = declared.filter((d) => d.enabled && d.touch === 'palette').map((d) => d.id);
      if (only.length > 0) out.push(`${a.id}: a desktop extra, but ${only.join(', ')} can only be reached through it`);
      continue;
    }
    const where = a.touch === 'menu' && a.via ? menuKey(a.via) : a.id;
    const p = probe(where);
    const what = a.touch === 'menu' ? (a.via ? `its menu entry [data-menu="${a.via}"]` : `a menu entry [data-action="${a.id}"]`) : `[data-action="${a.id}"]`;
    if (!p.found) out.push(`${a.id}: declared as a visible ${a.touch === 'menu' ? 'menu entry' : 'button'}, but no visible ${what} is on screen`);
    else if (p.width < MIN_TARGET - 0.5 || p.height < MIN_TARGET - 0.5) {
      out.push(`${a.id}: control is ${Math.round(p.width)}x${Math.round(p.height)}, smaller than ${MIN_TARGET}x${MIN_TARGET}`);
    } else if (!p.name) out.push(`${a.id}: control has no accessible name`);
    else if (!p.reachable) out.push(`${a.id}: control is covered by something else`);
  }
  return out;
}

/** Read the declared actions from the page. */
export async function declaredActions(page: Page): Promise<Declared[]> {
  return page.evaluate(() => {
    const w = window as unknown as { __flynnActions?: () => Declared[] };
    if (!w.__flynnActions) throw new Error('the page declares no actions (window.__flynnActions is missing)');
    return w.__flynnActions().map((a) => ({
      ...a,
      // a rogue registration with no touch field is reported, not hidden
      touch: a.touch ?? null,
      via: a.via ?? null,
    }));
  });
}

async function probeOne(page: Page, id: string): Promise<Probe> {
  const sel = id.startsWith('menu:') ? `[data-menu="${id.slice(5)}"]` : `[data-action="${id}"]`;
  return probeSelector(page, sel);
}

/** Probe the first visible element that matches a selector. */
export async function probeSelector(page: Page, sel: string): Promise<Probe> {
  const loc = page.locator(`${sel}:visible`).first();
  if ((await loc.count()) === 0) return { found: false, width: 0, height: 0, name: '', reachable: false };
  await loc.scrollIntoViewIfNeeded();
  const box = await loc.boundingBox();
  const info = await loc.evaluate((el) => {
    const at = () => {
      const r = el.getBoundingClientRect();
      const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      return !!hit && (hit === el || el.contains(hit));
    };
    // A control already inside the viewport is not scrolled, even when it sits
    // under the fixed bottom bar. A person scrolls it into the middle; so do
    // we, once. A control that stays covered there (page end, no room) fails.
    if (!at()) el.scrollIntoView({ block: 'center' });
    return {
      name: (el.getAttribute('aria-label') ?? el.textContent ?? '').trim(),
      reachable: at(),
    };
  });
  return { found: true, width: box?.width ?? 0, height: box?.height ?? 0, ...info };
}

/** Run the whole check on the page as it is now (phone viewport). Returns the problems. */
export async function touchProblems(page: Page): Promise<string[]> {
  const declared = await declaredActions(page);
  const probes = new Map<string, Probe>();
  for (const a of declared) if (a.touch === 'button' && a.enabled) probes.set(a.id, await probeOne(page, a.id));

  // the menu entries: with the menu open (the drawer, below 870 px)
  const inMenu = declared.filter((a) => a.touch === 'menu' && a.enabled);
  if (inMenu.length > 0) {
    const drawer = (page.viewportSize()?.width ?? 0) < 870;
    if (drawer) {
      await page.getByRole('button', { name: 'Open menu' }).click();
      const dlg = page.getByRole('dialog', { name: 'Menu' });
      await dlg.waitFor();
      await dlg.evaluate((el) => Promise.all(el.getAnimations().map((x) => x.finished)));
    }
    for (const a of inMenu) {
      const key = a.via ? menuKey(a.via) : a.id;
      probes.set(key, await probeOne(page, key));
    }
    if (drawer) {
      await page.keyboard.press('Escape');
      await page.getByRole('dialog', { name: 'Menu' }).waitFor({ state: 'hidden' });
    }
  }

  // the palette: its button, then every id it lists
  const button = page.locator('[data-action="palette.open"]:visible').first();
  const buttonVisible = (await button.count()) > 0;
  const listed = new Set<string>();
  if (buttonVisible) {
    await button.click();
    const items = page.locator('dialog[data-palette] [data-palette-item]');
    await items.first().waitFor();
    for (const id of await items.evaluateAll((els) => els.map((e) => e.getAttribute('data-palette-item') ?? ''))) {
      listed.add(id);
    }
    await page.keyboard.press('Escape');
    await page.locator('dialog[data-palette]').waitFor({ state: 'hidden' });
  }
  return findProblems(
    declared,
    (id) => probes.get(id) ?? { found: false, width: 0, height: 0, name: '', reachable: false },
    { buttonVisible, lists: (id) => listed.has(id) },
  );
}
