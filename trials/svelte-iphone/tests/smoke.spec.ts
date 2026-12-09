import { expect, test } from "@playwright/test";
import { clean, watch } from "./helpers";

// One tour through every piece. After EVERY step the test asserts zero securitypolicyviolation
// events and zero console errors / uncaught page errors / failed requests so far.

test("smoke tour under the strict CSP", async ({ page }) => {
  const w = await watch(page);
  const nav = page.getByRole("navigation", { name: "Views" }); // the bottom bar, not the Home cards

  // Home, and the meta tag is in the built page.
  await page.goto("./");
  await expect(page.getByRole("heading", { name: "Svelte iPhone trial" })).toBeVisible();
  await expect(page.locator('meta[http-equiv="Content-Security-Policy"]')).toHaveCount(1);
  await expect(page.getByTestId("first-screen")).not.toHaveText("measuring");
  await clean(w, "home");

  // Bottom sheet: open, URL state, touch target, drag the handle down to dismiss, Back does not reopen.
  await nav.getByRole("link", { name: "Sheet", exact: true }).click();
  await page.getByRole("button", { name: "Open sheet" }).click();
  const sheet = page.getByTestId("sheet");
  await expect(sheet).toBeVisible();
  await expect(page).toHaveURL(/sheet=1/);
  const handle = await page.getByTestId("sheet-handle").boundingBox();
  if (!handle) throw new Error("no handle");
  expect(handle.height, "sheet handle touch target").toBeGreaterThanOrEqual(44);
  const cx = handle.x + handle.width / 2;
  const cy = handle.y + handle.height / 2;
  await page.mouse.move(cx, cy);
  await page.mouse.down();
  for (let i = 1; i <= 10; i++) await page.mouse.move(cx, cy + i * 30, { steps: 2 });
  await page.mouse.up();
  await expect(sheet).toBeHidden();
  await expect(page).not.toHaveURL(/sheet=1/);
  await clean(w, "sheet dismissed by drag");
  await page.goBack(); // to Home: must NOT land on an open sheet
  await expect(page.getByRole("heading", { name: "What to try" })).toBeVisible();
  await expect(sheet).toBeHidden();
  await page.goForward();
  await expect(page.getByRole("button", { name: "Open sheet" })).toBeVisible();
  await expect(sheet).toBeHidden();
  await clean(w, "sheet history");

  // Board: keyboard move across columns, the live region says so, blur drops, grips are touch-sized.
  await nav.getByRole("link", { name: "Board", exact: true }).click();
  await page.locator("#card-c1").focus();
  await page.keyboard.press("Space");
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("Space");
  await expect(page.getByRole("list", { name: /Doing/ }).locator("#card-c1")).toHaveCount(1);
  await expect(page.getByTestId("board-live")).toContainText("Dropped Card 1");
  await page.locator("#card-c3").focus();
  await page.keyboard.press("Space");
  await expect(page.locator("#card-c3")).toHaveAttribute("aria-pressed", "true");
  await page.keyboard.press("Tab"); // focus leaves: the grab is dropped
  await expect(page.locator("#card-c3")).toHaveAttribute("aria-pressed", "false");
  const grip = await page.getByTestId("grip-c2").boundingBox();
  const done = await page.getByRole("list", { name: /Done/ }).boundingBox();
  if (!grip || !done) throw new Error("no board boxes");
  expect(grip.width, "grip width").toBeGreaterThanOrEqual(44);
  expect(grip.height, "grip height").toBeGreaterThanOrEqual(44);
  await page.mouse.move(grip.x + grip.width / 2, grip.y + grip.height / 2);
  await page.mouse.down();
  await page.mouse.move(done.x + done.width / 2, done.y + 20, { steps: 8 });
  await page.mouse.up();
  await expect(page.getByRole("list", { name: /Done/ }).locator("#card-c2")).toHaveCount(1);
  await clean(w, "board");

  // Tickets: virtualised, real row/cell structure, scroll, keyboard rows, palette jump, Back.
  await nav.getByRole("link", { name: "Tickets", exact: true }).click();
  await expect(page.getByTestId("ticket-count")).toContainText("5,000");
  expect(await page.locator('[role="row"]').count()).toBeLessThan(120);
  expect(await page.locator('[role="row"][data-index="0"] [role="cell"]').count()).toBe(3);
  const scroller = page.getByTestId("virtual-scroller");
  await scroller.evaluate((el) => (el.scrollTop = 4000 * 48));
  await expect(page.getByRole("button", { name: "T-4001", exact: true })).toBeVisible();
  // arrow keys move between rows and keep focus on a rendered row
  await page.getByRole("button", { name: "T-4001", exact: true }).focus();
  await page.keyboard.press("ArrowDown");
  await expect(page.getByRole("button", { name: "T-4002", exact: true })).toBeFocused();
  await scroller.evaluate((el) => (el.scrollTop = 100 * 48)); // focused row scrolled far out of the window
  expect(await page.locator('[role="row"][data-index="4001"]').count(), "focused row stays rendered").toBe(1);
  await clean(w, "tickets scroll");

  await page.getByRole("button", { name: "Open command palette" }).click();
  await expect(page.getByTestId("palette")).toBeVisible();
  await expect(page.getByRole("combobox", { name: "Command" })).toBeFocused();
  await page.keyboard.type("T-0042");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/sel=T-0042/);
  await expect(page).not.toHaveURL(/at=/);
  await expect(page).not.toHaveURL(/palette=/);
  await expect(page.getByRole("button", { name: "T-0042", exact: true })).toBeVisible();
  await page.goBack(); // palette entry was replaced: Back must not reopen it
  await expect(page.getByTestId("palette")).toBeHidden();
  await page.goForward();
  await page.getByRole("button", { name: "Open command palette" }).click();
  await expect(page.getByTestId("palette")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("palette")).toBeHidden();
  await page.goBack();
  await expect(page.getByTestId("palette")).toBeHidden();
  await page.goForward();
  await page.getByRole("button", { name: "Open command palette" }).click();
  await expect(page.getByRole("combobox", { name: "Command" })).toBeFocused(); // the chunk is lazy: wait before typing
  await page.keyboard.type("board");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/v=board/);
  await clean(w, "palette");

  // Parts: dialog, menu, tabs, combobox, focus.
  await nav.getByRole("link", { name: "Parts", exact: true }).click();
  const opener = page.getByRole("button", { name: "Open dialog" });
  await opener.click();
  await expect(page.getByTestId("dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("dialog")).toBeHidden();
  await expect(opener).toBeFocused();

  await page.getByRole("button", { name: "Actions menu" }).click();
  await page.getByRole("menuitem", { name: "Archive" }).click();
  await expect(page.getByTestId("menu-pick")).toHaveText("Archive");

  await page.getByRole("tab", { name: "Two" }).click();
  await expect(page.getByText("Second panel")).toBeVisible();
  await expect(page).toHaveURL(/tab=two/);

  const combo = page.getByRole("combobox", { name: "Place" });
  await page.getByRole("button", { name: "Show places" }).click();
  await page.getByRole("option", { name: "Loft" }).click();
  await expect(page.getByTestId("combo-value")).toHaveText("Loft");
  await expect(combo).toHaveValue("Loft");
  await combo.focus();
  await combo.pressSequentially("zzz"); // real key presses (they open the list); text matches nothing
  await expect(page.getByTestId("combo-list")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("combo-list")).toBeHidden();
  await expect(combo).toHaveValue("Loft"); // input text is reset on close
  await clean(w, "parts");

  // Docs: PDF.js page and CodeMirror note, lazy-loaded; flip pages quickly (render race).
  await nav.getByRole("link", { name: "Docs", exact: true }).click();
  await page.getByRole("button", { name: "Load PDF viewer" }).click();
  await expect(page.getByTestId("pdf-canvas")).toHaveAttribute("data-status", "ready", { timeout: 30_000 });
  const next = page.getByRole("button", { name: "Next" });
  const prev = page.getByRole("button", { name: "Previous" });
  await next.click();
  await prev.click();
  await next.click();
  await expect(page.getByTestId("pdf-page")).toContainText("Page 2");
  await expect(page.getByTestId("pdf-canvas")).toHaveAttribute("data-status", "ready");
  await page.getByRole("button", { name: "Load note editor" }).click();
  const editor = page.getByTestId("note-host").locator(".cm-content");
  await editor.click();
  await page.keyboard.type(" Hello.");
  await expect(page.getByTestId("note-length")).not.toContainText("0 characters");
  await clean(w, "docs");

  // Router: a reload keeps the view; Back works.
  await page.reload();
  await expect(page.getByRole("heading", { name: "Docs" })).toBeVisible();
  await page.goBack();
  await clean(w, "reload and back");
});
