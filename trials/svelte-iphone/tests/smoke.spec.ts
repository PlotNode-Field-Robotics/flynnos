import { expect, test } from "@playwright/test";
import { collectViolations, watch } from "./helpers";

// One tour through every piece. The test FAILS on any securitypolicyviolation event
// and on any console error or uncaught page error, in addition to the functional checks.

test("smoke tour under the strict CSP", async ({ page }) => {
  const w = await watch(page);

  // Home, and the meta tag is in the built page.
  await page.goto("./");
  await expect(page.getByRole("heading", { name: "Svelte iPhone trial" })).toBeVisible();
  await expect(page.locator('meta[http-equiv="Content-Security-Policy"]')).toHaveCount(1);
  await expect(page.getByTestId("first-screen")).not.toHaveText("measuring");

  // Bottom sheet: open, URL state, drag the handle down to dismiss.
  await page.getByRole("link", { name: "Sheet" }).click();
  await page.getByRole("button", { name: "Open sheet" }).click();
  const sheet = page.getByTestId("sheet");
  await expect(sheet).toBeVisible();
  await expect(page).toHaveURL(/sheet=1/);
  const handle = await page.getByTestId("sheet-handle").boundingBox();
  if (!handle) throw new Error("no handle");
  const cx = handle.x + handle.width / 2;
  const cy = handle.y + handle.height / 2;
  await page.mouse.move(cx, cy);
  await page.mouse.down();
  for (let i = 1; i <= 10; i++) await page.mouse.move(cx, cy + i * 30, { steps: 2 });
  await page.mouse.up();
  await expect(sheet).toBeHidden();
  await expect(page).not.toHaveURL(/sheet=1/);

  // Board: keyboard move across columns, then the live region says so.
  await page.getByRole("link", { name: "Board" }).click();
  const card = page.locator("#card-c1");
  await card.focus();
  await page.keyboard.press("Space");
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("Space");
  await expect(page.getByRole("list", { name: /Doing/ }).locator("#card-c1")).toHaveCount(1);
  await expect(page.getByTestId("board-live")).toContainText("Dropped Card 1");
  // Pointer drag from the grip to the Done column.
  const grip = await page.getByTestId("grip-c2").boundingBox();
  const done = await page.getByRole("list", { name: /Done/ }).boundingBox();
  if (!grip || !done) throw new Error("no board boxes");
  await page.mouse.move(grip.x + grip.width / 2, grip.y + grip.height / 2);
  await page.mouse.down();
  await page.mouse.move(done.x + done.width / 2, done.y + 20, { steps: 8 });
  await page.mouse.up();
  await expect(page.getByRole("list", { name: /Done/ }).locator("#card-c2")).toHaveCount(1);

  // Tickets: virtualised (few DOM rows for 5,000), scroll, filter, palette.
  await page.getByRole("link", { name: "Tickets" }).click();
  await expect(page.getByTestId("ticket-count")).toContainText("5,000");
  const rowCount = await page.locator('[role="row"]').count();
  expect(rowCount).toBeLessThan(120);
  await page.getByTestId("virtual-scroller").evaluate((el) => (el.scrollTop = 4000 * 48));
  await expect(page.locator('[data-id="T-4001"]')).toBeVisible();
  await page.getByRole("button", { name: "Open command palette" }).click();
  await expect(page.getByTestId("palette")).toBeVisible();
  await page.keyboard.type("T-0042");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/sel=T-0042/);
  await expect(page.locator('[data-id="T-0042"]')).toBeVisible();
  await page.getByRole("button", { name: "Open command palette" }).click();
  await page.keyboard.type("board");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/v=board/);

  // Parts: dialog, menu, tabs, combobox, focus.
  await page.getByRole("link", { name: "Parts" }).click();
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

  await page.getByRole("button", { name: "Show places" }).click();
  await page.getByRole("option", { name: "Loft" }).click();
  await expect(page.getByTestId("combo-value")).toHaveText("Loft");

  // Docs: PDF.js page and CodeMirror note, lazy-loaded.
  await page.getByRole("link", { name: "Docs" }).click();
  await page.getByRole("button", { name: "Load PDF viewer" }).click();
  await expect(page.getByTestId("pdf-canvas")).toHaveAttribute("data-status", "ready", { timeout: 30_000 });
  await page.getByRole("button", { name: "Next" }).click();
  await expect(page.getByTestId("pdf-page")).toContainText("Page 2");
  await page.getByRole("button", { name: "Load note editor" }).click();
  const editor = page.getByTestId("note-host").locator(".cm-content");
  await editor.click();
  await page.keyboard.type(" Hello.");
  await expect(page.getByTestId("note-length")).not.toContainText("0 characters");

  // Router: a reload keeps the view; Back works.
  await page.reload();
  await expect(page.getByRole("heading", { name: "Docs" })).toBeVisible();
  await page.goBack();

  await collectViolations(page, w);
  expect(w.violations, "CSP violations").toEqual([]);
  expect(w.consoleErrors, "console errors").toEqual([]);
});
