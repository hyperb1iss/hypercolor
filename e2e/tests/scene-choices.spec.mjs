import { test, expect } from "@playwright/test";

import { FIRST, HAZE, SECOND, layer, openHistory } from "./studio-history-fixture.mjs";

const EVENING = "44444444-4444-4444-8444-444444444444";
const EARLIER = "55555555-5555-4555-8555-555555555555";

const saved = (id, name, covers = [FIRST, SECOND]) => ({
  id, name, enabled: true, priority: 50, mutation_mode: "live", covers, active_zones: [],
});

// A reply that waits: `hold()` makes the next ones wait for `release()`.
function gate() {
  let open = Promise.resolve();
  let release = () => {};
  let waiting = 0;
  return {
    pass: async () => { waiting += 1; await open; waiting -= 1; },
    hold: () => { open = new Promise((resolve) => { release = resolve; }); },
    release: () => release(),
    waiting: () => waiting,
  };
}

for (const [how, keep] of [
  ["Keep zone", (page) => page.getByRole("button", { name: "Keep zone" }).click()],
  ["Escape", (page) => page.keyboard.press("Escape")],
]) {
  test(`${how} cancels a zone delete that is still checking the saved scenes`, async ({ page }) => {
    const library = gate();
    const { writes, scene } = await openHistory(page, {
      saved: [saved(EVENING, "Evening")], beforeSavedReply: library.pass,
    });
    await page.getByRole("tab", { name: /Accent lights/ }).click();
    const ask = async () => {
      await page.getByTitle("Zone options").click();
      await page.getByRole("menuitem", { name: "Delete zone" }).click();
    };
    const dialog = page.getByRole("alertdialog");
    await ask();
    await expect(dialog).toContainText("1 saved scene loses what it shows here.");

    library.hold();
    await dialog.getByRole("button", { name: "Delete zone" }).click();
    await expect.poll(library.waiting).toBe(1);
    await expect(dialog.getByRole("button", { name: "Keep zone" })).toBeFocused();
    await keep(page);
    await expect(dialog).toBeHidden();
    library.release();
    await expect.poll(library.waiting).toBe(0);
    await page.waitForTimeout(500);
    expect(writes).toEqual([]);
    expect(scene.zones.map((zone) => zone.id)).toContain(SECOND);

    // Asked again and left alone, it goes.
    await ask();
    await dialog.getByRole("button", { name: "Delete zone" }).click();
    await expect.poll(() => writes.map((write) => write.method)).toEqual(["DELETE"]);
  });
}

test("the command palette runs the result that was highlighted, wherever it moved", async ({ page }) => {
  const library = [saved(EVENING, "Zephyr Evening")];
  const { unexpected, announce } = await openHistory(page, { saved: library });
  await page.keyboard.press("Control+k");
  const palette = page.getByRole("dialog", { name: "Command palette" });
  await palette.getByRole("combobox").fill("zephyr");
  const highlighted = palette.locator('[role="option"][aria-selected="true"]');
  await expect(highlighted).toContainText("Zephyr Evening");

  // Another client saves a scene that is listed first.
  library.unshift(saved(EARLIER, "Zephyr Dawn"));
  announce("scene_library_changed");
  await expect(palette.getByRole("option")).toHaveCount(2);
  await expect(highlighted).toContainText("Zephyr Evening");
  await page.keyboard.press("Enter");
  await expect.poll(() => unexpected.map((write) => write.path)).toEqual([`/api/v1/scenes/${EVENING}/activate`]);
});

test("the command palette runs nothing when the highlighted result is gone", async ({ page }) => {
  const library = [saved(EVENING, "Zephyr Evening"), saved(EARLIER, "Zephyr Dawn")];
  const { unexpected, announce } = await openHistory(page, { saved: library });
  await page.keyboard.press("Control+k");
  const palette = page.getByRole("dialog", { name: "Command palette" });
  await palette.getByRole("combobox").fill("zephyr");
  await page.keyboard.press("ArrowDown");
  const highlighted = palette.locator('[role="option"][aria-selected="true"]');
  await expect(highlighted).toContainText("Zephyr Dawn");

  library.pop();
  announce("scene_library_changed");
  await expect(palette.getByRole("option")).toHaveCount(1);
  await page.keyboard.press("Enter");
  await page.waitForTimeout(300);
  expect(unexpected, "nobody chose what is left").toEqual([]);
  await expect(highlighted).toContainText("Zephyr Evening");
  await page.keyboard.press("Enter");
  await expect.poll(() => unexpected.map((write) => write.path)).toEqual([`/api/v1/scenes/${EVENING}/activate`]);
});

test("a phone's Take off checklist hands focus back when it closes", async ({ page }) => {
  const { scene, announce } = await openHistory(page, {
    placedStand: true, standLayer: true, saved: [saved(EVENING, "Evening")],
  });
  const shows = (id, name) => {
    for (const zone of scene.zones) zone.scene = { id, name, mutation_mode: "live" };
    announce();
  };
  shows(EVENING, "Evening");
  await page.setViewportSize({ width: 390, height: 844 });
  await page.locator(".phone-now-playing button[aria-haspopup=dialog]").click();
  const scenes = page.getByRole("region", { name: "Scenes" });
  const takeOff = scenes.getByRole("button", { name: "Take Evening off some of its zones" });

  await takeOff.focus();
  await page.keyboard.press("Enter");
  await expect(scenes.getByRole("button", { name: "Cancel" })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(takeOff).toBeFocused();

  // The scene goes off everywhere, and the button with it.
  await page.keyboard.press("Enter");
  await expect(scenes.getByRole("button", { name: "Cancel" })).toBeFocused();
  shows("00000000-0000-0000-0000-000000000000", "Default");
  await expect(scenes.getByRole("button", { name: "Cancel" })).toBeHidden();
  await expect(scenes.getByRole("button", { name: /^Evening/ })).toBeFocused();
});

test("a rebuilt zone gets no layers while nobody can say which scene it shows", async ({ page }) => {
  let failures = 0;
  const evening = { id: EVENING, name: "Evening", mutation_mode: "live" };
  const { scene, writes, undo, announce } = await openHistory(page, {
    saved: [], failSceneRead: () => failures > 0 && (failures -= 1) >= 0,
    madeIn: { id: EARLIER, name: "Dawn", mutation_mode: "live" },
  });
  Object.assign(scene.zones[1], { scene: evening, layers: [layer(HAZE, "Haze")] });
  announce();
  await page.getByRole("tab", { name: /Accent lights/ }).click();
  await page.getByTitle("Zone options").click();
  await page.getByRole("menuitem", { name: "Delete zone" }).click();
  await expect.poll(() => writes.map((write) => write.method)).toEqual(["DELETE"]);
  await expect(undo).toBeEnabled();

  // The zone is made again and shows Dawn. The read that would say so fails,
  // and the one after it does not.
  page.on("response", (response) => {
    if (response.request().method() === "POST" && response.url().endsWith("/scene/zones")) failures = 1;
  });
  await undo.click();
  await expect(page.getByText(/^Restored Accent lights, but/)).toBeVisible();
  expect(writes.filter((write) => write.path.endsWith("/layers"))).toEqual([]);
});

test("zone audio can be turned off and undone without muting another zone", async ({ page }) => {
  const { writes, scene, undo } = await openHistory(page);
  await page.getByRole("tab", { name: /Accent lights/ }).click();
  const audio = page.getByRole("menuitemcheckbox", { name: "React to audio" });
  await page.getByTitle("Zone options").click();
  await expect(audio).toBeChecked();
  await audio.click();
  await expect.poll(() => scene.zones[1].audio).toBe("none");
  await expect(undo).toBeEnabled();
  await page.getByTitle("Zone options").click();
  await expect(audio).not.toBeChecked();
  await expect(page.getByRole("menuitem", { name: "Rename", exact: true })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(audio).toBeHidden();
  await undo.click();
  await expect.poll(() => scene.zones[1].audio).toBe("rig");
  expect(writes.map((w) => w.body)).toEqual([{ audio: "none" }, { audio: "rig" }]);
  expect(writes.every((w) => w.path.endsWith(SECOND))).toBe(true);
});
