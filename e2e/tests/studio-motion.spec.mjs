import { test, expect } from "@playwright/test";
import { openHistory, FIRST, SECOND } from "./studio-history-fixture.mjs";

const tab = (page, id) => page.locator(`#zone-tab-${id}`);

test("Studio keeps its canvas and tab geometry through rapid selection", async ({ page }) => {
  await openHistory(page);
  await expect(page.locator(".studio-tab-indicator")).toBeVisible();
  await page.evaluate(() => {
    window.motionCanvas = document.querySelector("[data-studio-canvas]");
    window.motionIndicator = document.querySelector(".studio-tab-indicator");
    window.motionTabs = [...document.querySelectorAll("[data-zone-tab]")].map((el) => el.getBoundingClientRect().toJSON());
  });
  for (const id of [SECOND, FIRST, SECOND]) await tab(page, id).click();
  await expect(tab(page, SECOND)).toHaveAttribute("aria-selected", "true");
  await expect.poll(() => page.evaluate(() => {
    const active = document.querySelector('[role="tab"][aria-selected="true"]').parentElement.getBoundingClientRect();
    const line = document.querySelector(".studio-tab-indicator").getBoundingClientRect();
    return Math.abs(line.left - active.left - 8) < 1 && Math.abs(line.width - active.width + 16) < 1;
  })).toBe(true);
  expect(await page.evaluate(() => ({
    canvas: window.motionCanvas === document.querySelector("[data-studio-canvas]"),
    indicator: window.motionIndicator === document.querySelector(".studio-tab-indicator"),
    tabs: [...document.querySelectorAll("[data-zone-tab]")].every((el, i) => {
      const rect = el.getBoundingClientRect();
      return rect.x === window.motionTabs[i].x && rect.width === window.motionTabs[i].width;
    }),
  }))).toEqual({ canvas: true, indicator: true, tabs: true });
});

test("Studio disclosures keep their contents and return composition focus", async ({ page }) => {
  await openHistory(page, { placedStand: true });
  const disclosure = page.locator(`#pane-zone-${SECOND} .studio-disclosure`);
  const toggle = page.locator(`#pane-zone-toggle-${SECOND}`);
  await expect(disclosure).toHaveAttribute("inert", "");
  await toggle.click();
  await expect(disclosure).toHaveAttribute("data-open", "true");
  await disclosure.evaluate((el) => { window.disclosureBody = el.firstElementChild; });
  await toggle.click();
  await expect(disclosure).toHaveAttribute("aria-hidden", "true");
  await toggle.click();
  expect(await disclosure.evaluate((el) => el.firstElementChild === window.disclosureBody)).toBe(true);

  const trigger = page.locator("#studio-composition-trigger");
  const panel = page.locator("#studio-composition-panel");
  await trigger.click();
  expect(await panel.evaluate((el) => getComputedStyle(el).transitionProperty)).toBe("translate");
  await expect(trigger).toHaveAttribute("aria-expanded", "true");
  await expect(panel.getByTitle("Close the composition panel")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(panel).toHaveAttribute("inert", "");
  await expect(trigger).toBeFocused();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);

  const frames = await trigger.evaluate(async (button) => {
    const panel = document.querySelector("#studio-composition-panel");
    await Promise.all(panel.getAnimations().map((animation) => animation.finished));
    button.click();
    const frames = [];
    for (let frame = 0; frame < 20; frame++) {
      await new Promise(requestAnimationFrame);
      frames.push({ x: panel.getBoundingClientRect().x, scroll: panel.parentElement.scrollLeft });
    }
    return frames;
  });
  expect(frames.every((frame) => frame.scroll === 0)).toBe(true);
  expect(frames.some((frame) => frame.x > frames.at(-1).x + 1 && frame.x < 1600)).toBe(true);
});

test("Layers leaves the live Stage usable as the available space changes", async ({ page }) => {
  const fixture = await openHistory(page, { placedStand: true, standLayer: true });
  const trigger = page.locator("#studio-composition-trigger");
  const panel = page.locator("#studio-composition-panel");
  const close = panel.getByTitle("Close the composition panel");
  const canvas = page.locator("[data-studio-canvas]");
  const original = await canvas.elementHandle();
  await page.setViewportSize({ width: 1024, height: 800 });
  await trigger.click();
  await expect(close).toBeFocused();
  for (const width of [1024, 1280, 1600]) {
    await page.setViewportSize({ width, height: 800 });
    await expect.poll(async () => {
      const preview = await canvas.boundingBox();
      const layers = await panel.boundingBox();
      return preview.width > 180 && preview.height > 120 && layers.height > 120 &&
        layers.y + layers.height <= 801 && layers.x + layers.width <= width + 1 &&
        (width === 1600
          ? preview.x + preview.width <= layers.x
          : preview.y + preview.height <= layers.y);
    }).toBe(true);
    await expect(close).toBeFocused();
    expect(await canvas.evaluate((node, first) => node === first, original)).toBe(true);
  }
  // At one window width, widening Devices leaves too little room for a
  // side rail. The sheet's divider works by keyboard and pointer.
  await page.setViewportSize({ width: 1520, height: 800 });
  const divider = page.getByRole("separator", { name: "Stage height" });
  await expect(divider).toBeHidden();
  const rail = await page.locator(".studio-workspace .resize-handle-zone").first().boundingBox();
  await page.mouse.move(rail.x + rail.width / 2, rail.y + 80);
  await page.mouse.down();
  await page.mouse.move(rail.x + 180, rail.y + 80);
  await page.mouse.up();
  await expect(divider).toBeVisible();
  const before = await panel.boundingBox();
  await divider.press("ArrowUp");
  expect((await panel.boundingBox()).y).toBeLessThan(before.y);
  const grip = await divider.boundingBox();
  await page.mouse.move(grip.x + grip.width / 2, grip.y + grip.height / 2);
  await page.mouse.down();
  await page.mouse.move(grip.x + grip.width / 2, grip.y + 80);
  await page.mouse.up();
  expect((await panel.boundingBox()).y).toBeGreaterThan(before.y);
  await divider.focus();
  await page.keyboard.press("Escape");
  await expect(trigger).toBeFocused();
  expect(fixture.writes).toEqual([]);
});

test("The phone editor keeps the Stage in view down to the last layer control", async ({ page }) => {
  const fixture = await openHistory(page, { placedStand: true, standLayer: true });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(new URL("/studio?view=editor", page.url()).href);
  await page.locator("#studio-composition-trigger").click();
  const panel = page.locator("#studio-composition-panel");
  const canvas = page.locator("[data-studio-canvas]");
  const disclosure = panel.getByText("Transform & Color", { exact: true }).last();
  await disclosure.click();
  const last = panel.getByTitle("Type a value").last();
  await last.scrollIntoViewIfNeeded();
  // Playwright verifies the control receives pointer events above the mini player.
  await last.click({ trial: true });
  await expect(canvas).toBeInViewport({ ratio: 1 });
  const preview = await canvas.boundingBox();
  expect(preview.y + preview.height).toBeLessThanOrEqual((await panel.boundingBox()).y);
  expect(fixture.writes).toEqual([]);
});

test("Studio honors reduced motion in both themes", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await openHistory(page);
  for (const theme of ["dark", "light"]) {
    await page.evaluate((theme) => document.documentElement.dataset.theme = theme, theme);
    await tab(page, SECOND).click();
    expect(await page.evaluate(() => ({
      indicator: getComputedStyle(document.querySelector(".studio-tab-indicator")).transitionDuration,
      panel: getComputedStyle(document.querySelector(".studio-composition-panel")).transitionDuration,
      disclosure: getComputedStyle(document.querySelector(".studio-disclosure")).transitionDuration,
      content: getComputedStyle(document.querySelector(".studio-zone-content")).animationName,
    }))).toEqual({ indicator: "0s", panel: "0s", disclosure: "0s", content: "none" });
    await tab(page, FIRST).click();
  }
});

test("Studio drag feedback stays mounted and clamps continuously at the edge", async ({ page }) => {
  const fixture = await openHistory(page);
  await tab(page, SECOND).click();
  await tab(page, FIRST).click();
  await page.evaluate(async () => {
    await Promise.all([...document.querySelectorAll(".studio-zone-content")].flatMap((el) => el.getAnimations().map((animation) => animation.finished)));
    window.dragSettles = [];
    document.addEventListener("animationstart", (event) => {
      if (event.animationName.startsWith("studio-settle")) window.dragSettles.push(event.animationName);
    });
  });
  const source = page.getByRole("button", { name: "Laptop stand 12 LEDs · Fixture", exact: true });
  const sourceBox = await source.boundingBox();
  await page.mouse.move(sourceBox.x + 30, sourceBox.y + 15);
  await page.mouse.down();
  await page.mouse.move(sourceBox.x + 50, sourceBox.y + 15);
  const ghost = page.locator("[data-studio-drag-ghost]");
  await expect(ghost).toBeVisible();
  await page.evaluate(() => {
    window.dragGhost = document.querySelector("[data-studio-drag-ghost]");
    window.dragPreview = document.querySelector("[data-studio-drop-preview]");
    window.dragPoint = document.querySelector("[data-studio-drop-point]");
  });
  const canvas = await page.locator("[data-studio-canvas]").boundingBox();
  await page.mouse.move(canvas.x + canvas.width / 2, canvas.y + canvas.height / 2);
  await page.mouse.move(canvas.x + canvas.width / 2 + 30, canvas.y + canvas.height / 2 + 30);
  expect(await page.evaluate(() => ({
    ghost: window.dragGhost === document.querySelector("[data-studio-drag-ghost]"),
    preview: window.dragPreview === document.querySelector("[data-studio-drop-preview]"),
    point: window.dragPoint === document.querySelector("[data-studio-drop-point]"),
  }))).toEqual({ ghost: true, preview: true, point: true });
  const positions = [];
  for (const x of [1290, 1310, 1330, 1350, 1370, 1390, 1450, 1590]) {
    await page.mouse.move(x, 650);
    positions.push((await ghost.boundingBox()).x);
  }
  expect(positions.every((x, i) => i === 0 || x >= positions[i - 1])).toBe(true);
  expect(positions.at(-1) + (await ghost.boundingBox()).width).toBeLessThanOrEqual(1592);
  const destination = await tab(page, SECOND).boundingBox();
  await page.mouse.move(destination.x + destination.width / 2, destination.y + destination.height / 2);
  await expect(tab(page, SECOND)).toHaveAttribute("aria-selected", "true");
  await expect(ghost).toBeVisible();
  expect(await page.evaluate(() => window.dragGhost === document.querySelector("[data-studio-drag-ghost]"))).toBe(true);
  await page.keyboard.press("Escape");
  await page.mouse.up();
  await expect(ghost).toHaveCount(0);
  expect(await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve(window.dragSettles)))))).toEqual([]);
  expect(fixture.writes).toEqual([]);
});
