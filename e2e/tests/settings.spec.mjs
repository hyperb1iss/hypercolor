import { expect, test } from "@playwright/test";

import { getStack } from "./helpers.mjs";

/**
 * Open Settings with the browser's own save dialog watched. Headless Chromium
 * checks what it is asked for as usual, then answers as if the user had
 * cancelled. With `choose`, a file is picked in the page's private storage
 * once the browser has accepted the request.
 */
async function openBackups(page, { choose }) {
  await page.addInitScript((choose) => {
    const ask = window.showSaveFilePicker.bind(window);
    window.dialogs = [];
    window.showSaveFilePicker = async (options) => {
      try {
        return await ask(options);
      } catch (error) {
        window.dialogs.push(error.name);
        if (!choose || error.name !== "AbortError") throw error;
        const files = await navigator.storage.getDirectory();
        return files.getFileHandle(options.suggestedName, { create: true });
      }
    };
  }, choose);
  await page.goto(`${getStack().appOrigin}/settings`, { waitUntil: "domcontentloaded" });
  const section = page.locator("#section-backups");
  return { section, download: section.getByRole("button", { name: "Download backup" }) };
}

const dialogs = (page) => page.evaluate(() => window.dialogs);

test("cancelling the backup save dialog leaves the page as it was", async ({ page }) => {
  const { section, download } = await openBackups(page, { choose: false });
  const exports = [];
  page.on("request", (request) => {
    if (request.url().endsWith("/backups/export")) exports.push(request.url());
  });
  await download.click();
  await expect.poll(() => dialogs(page)).toEqual(["AbortError"]);
  await expect(download).toBeEnabled();
  await expect(section.getByRole("alert")).toHaveCount(0);
  await expect(section.getByRole("status")).toBeEmpty();
  expect(exports).toEqual([]);
});

test("a backup is saved to the file chosen in the browser's dialog", async ({ page }) => {
  const { section, download } = await openBackups(page, { choose: true });
  await download.click();
  await expect(section.getByRole("status")).toHaveText("Backup downloaded.");
  await expect(section.getByRole("alert")).toHaveCount(0);
  const format = await page.evaluate(async () => {
    const files = await navigator.storage.getDirectory();
    const backup = await files.getFileHandle("hypercolor.hypercolor-backup");
    return (await backup.getFile()).slice(257, 262).text();
  });
  expect(format).toBe("ustar");
});

// macOS lists an app under a permission only after the app has asked for it.
test("macOS permissions ask first and open System Settings second", async ({ page }) => {
  const permissions = [
    ["capture", "screen", "Screen Recording"],
    ["input", "interaction", "Input Monitoring"],
  ];
  await page.route("**/api/v1/system", async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    body.data.status.input.sources = permissions.map(([, kind]) => ({
      source_id: kind, kind, backend: "macos", configured: true, consented: true, demanded: false,
      active_consumer_count: 0, state: "starting", freshness: "awaiting_sample",
      source_graph_generation: 1, session_generation: 1, resource_count: 0,
      denied_resource_count: 0, retired: false,
      action_issue: { code: "authorization_required", message: "Permission needed", retryable: true },
    }));
    await route.fulfill({ response, json: body });
  });
  await page.goto(`${getStack().appOrigin}/settings`, { waitUntil: "domcontentloaded" });
  for (const [section, , permission] of permissions) {
    const row = page.locator(`#section-${section} .setting-row`).filter({ hasText: permission });
    await expect(row).toContainText("Press Allow, then turn on Hypercolor in System Settings.");
    await expect(row.getByRole("button")).toHaveText(["Allow", `Open ${permission}`]);
  }
});
