import path from "node:path";
import { pathToFileURL } from "node:url";

import { expect, test } from "@playwright/test";

import { repoRoot } from "../harness/state.mjs";

/** Every family the clock faces offer for their digits. */
const FONTS = [
  "Orbitron", "Audiowide", "Bebas Neue", "Exo 2", "Rajdhani", "Space Mono", "JetBrains Mono",
];

const CLOCKS = [
  { name: "neon-clock", font: "headlineFont", digit: ".hc-neon-clock__digit", line: ".hc-neon-clock__time" },
  { name: "silkcircuit-hud", font: "heroFont", digit: ".hc-silk-hud__digit", line: ".hc-silk-hud__time" },
];

const PANELS = [
  { shape: "round", class: "pump-lcd", width: 480, height: 480, circular: true },
  { shape: "wide", class: "strip", width: 960, height: 160, circular: false },
];

/** Where the digits' type and the whole line sit, in panel pixels. */
function measure(page, clock) {
  return page.evaluate(({ digit, line }) => {
    const extent = (element) => {
      const range = document.createRange();
      range.selectNodeContents(element);
      const { left, right, top, bottom } = range.getBoundingClientRect();
      return { left, right, top, bottom };
    };
    const [h0, h1, m0, m1] = [...document.querySelectorAll(digit)].map(extent);
    const { left, right, top, bottom } = document.querySelector(line).getBoundingClientRect();
    return { gaps: [h1.left - h0.right, m1.left - m0.right], line: { left, right, top, bottom } };
  }, clock);
}

for (const clock of CLOCKS) {
  test(`${clock.name} keeps its digits apart and on the panel in every font`, async ({ browser }) => {
    const face = pathToFileURL(path.join(repoRoot, "effects", "hypercolor", `${clock.name}.html`));
    for (const panel of PANELS) {
      for (const font of FONTS) {
        const context = await browser.newContext({
          viewport: { width: panel.width, height: panel.height },
        });
        // A built face carries its fonts; nothing here may come from a network.
        await context.route(/^https?:/, (route) => route.abort());
        const page = await context.newPage();
        await page.clock.install({ time: new Date(2026, 0, 1, 20, 5, 28) });
        await page.addInitScript(({ panel, key, font }) => {
          window[key] = font;
          window.hypercolor = {
            display: {
              ...panel, apiVersion: 1, targetFps: 30, pixelFormat: "rgb",
              safeArea: { x: 0, y: 0, width: panel.width, height: panel.height },
            },
          };
        }, { panel, key: clock.font, font });
        await page.goto(face.href);
        const where = `${font} on a ${panel.shape} panel`;
        await expect.poll(
          // `document.fonts.check` would accept a copy installed on this machine.
          () => page.evaluate((name) => [...document.fonts].some(
            ({ family, status }) => family.replace(/["']/g, "") === name && status === "loaded",
          ), font),
          { message: `${where} loads its font` },
        ).toBe(true);
        // Past the entrance, and past the measure that sees the loaded font.
        await page.clock.runFor(3_000);

        const { gaps, line } = await measure(page, clock);
        expect(Math.min(...gaps), `${where}: gap between digits`).toBeGreaterThanOrEqual(0);
        const corners = [line.left, line.right].flatMap((x) => [line.top, line.bottom].map((y) => [x, y]));
        for (const [x, y] of corners) {
          const inside = panel.circular
            ? Math.hypot(x - panel.width / 2, y - panel.height / 2) <= panel.width / 2
            : x >= 0 && x <= panel.width;
          expect(inside, `${where}: ${Math.round(x)}, ${Math.round(y)} is on the panel`).toBe(true);
        }
        await context.close();
      }
    }
  });
}
