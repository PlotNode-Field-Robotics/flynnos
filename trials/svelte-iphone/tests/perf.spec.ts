import { test } from "@playwright/test";
import { appendFileSync } from "node:fs";

// Report-only: a 4x CPU-throttled Chromium run as the repeatable stand-in for a slow device.
// Timings go to the file named by TRIAL_PERF_OUT (CI points it at the job summary). Never fails on speed.

test("@perf 4x CPU throttle timings", async ({ page, browserName }) => {
  test.skip(browserName !== "chromium", "CPU throttling is a Chromium DevTools feature");
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setCPUThrottlingRate", { rate: 4 });

  const rows: [string, number][] = [];
  const time = async (name: string, fn: () => Promise<void>) => {
    const t0 = Date.now();
    await fn();
    rows.push([name, Date.now() - t0]);
  };

  await time("load to first screen", async () => {
    await page.goto("./");
    await page.getByTestId("first-screen").filter({ hasNotText: "measuring" }).waitFor();
  });
  const firstScreen = await page.getByTestId("first-screen").innerText();

  await time("open tickets view", async () => {
    await page.getByRole("navigation", { name: "Views" }).getByRole("link", { name: "Tickets", exact: true }).click();
    await page.getByTestId("ticket-count").waitFor();
  });
  await time("scroll 5,000 rows (50 jumps)", async () => {
    await page.getByTestId("virtual-scroller").evaluate(async (el) => {
      for (let i = 0; i < 50; i++) {
        el.scrollTop = i * 4800;
        await new Promise((r) => requestAnimationFrame(() => r(null)));
      }
    });
  });
  await time("open palette and type", async () => {
    await page.getByRole("button", { name: "Open command palette" }).click();
    await page.getByTestId("palette").waitFor();
    await page.keyboard.type("tickets", { delay: 20 });
  });
  await page.keyboard.press("Escape");
  await time("open sheet", async () => {
    await page.goto("./?v=sheet");
    await page.getByRole("button", { name: "Open sheet" }).click();
    await page.getByTestId("sheet").waitFor();
  });

  let md = "### 4x CPU-throttled Chromium (report only)\n\n| step | ms |\n|---|---:|\n";
  md += `| first screen (in-page mark) | ${firstScreen.replace(" ms", "")} |\n`;
  for (const [n, ms] of rows) md += `| ${n} | ${ms} |\n`;
  console.log(md);
  if (process.env.TRIAL_PERF_OUT) appendFileSync(process.env.TRIAL_PERF_OUT, `${md}\n`);
});
