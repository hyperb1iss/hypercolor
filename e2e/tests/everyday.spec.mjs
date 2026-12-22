import { expect, test } from "@playwright/test";

import { daemonHeaders, getStack } from "./helpers.mjs";
import { BASE, FIRST, SECOND, layer } from "./studio-history-fixture.mjs";

test.use({ hasTouch: true });

const envelope = (data) => ({
  data, meta: { api_version: "v1", request_id: "everyday", timestamp: "2026-11-25T00:00:00Z" },
});

const writes = async (page) => {
  const pending = [];
  await page.route("**/api/v1/config/keys/*", (route) => { pending.push(route); });
  return pending;
};

async function reply(route, pendingRestart = [], persisted = true) {
  await route.fulfill({ json: envelope({
    key: new URL(route.request().url()).pathname.split("/").at(-1),
    value: route.request().postDataJSON(),
    live: !pendingRestart.length, requires_restart: Boolean(pendingRestart.length),
    pending_restart: pendingRestart, persisted, path: "fixture.toml",
  }) });
}

async function settings(page, path, wait = Promise.resolve()) {
  await page.routeWebSocket(/\/api\/v1\/ws(?:\?|$)/, () => {});
  await page.route("**/api/v1/config", async (route) => {
    await wait;
    await route.fulfill({ json: envelope({ schema_version: 7, audio: { enabled: true } }) });
  });
  await page.goto(getStack().appOrigin + path, { waitUntil: "domcontentloaded" });
}

test("cold Settings link focuses Discovery once after delayed configuration", async ({ page }) => {
  let ready;
  const loading = new Promise((resolve) => { ready = resolve; });
  const pending = await writes(page);
  await settings(page, "/settings?focus=discovery", loading);
  await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
  const discovery = page.locator("#section-discovery");
  await expect(discovery).toHaveCount(0);
  ready();
  await expect(discovery).toBeFocused();
  await page.evaluate(() => document.fonts.ready);
  const position = await discovery.evaluate((section) => ({
    section: section.getBoundingClientRect().top,
    title: section.querySelector("h2").getBoundingClientRect().top,
    toolbarBottom: section.closest(".page-scroll").getBoundingClientRect().top,
  }));
  expect(position.section).toBeLessThan(160);
  expect(position.section).toBeGreaterThanOrEqual(88);
  expect(position.title).toBeGreaterThanOrEqual(position.toolbarBottom);
  const toggle = page.getByRole("switch", { name: "React to sleep and lock" });
  await toggle.focus();
  await toggle.press("Space");
  await expect.poll(() => pending.length).toBe(1);
  await reply(pending[0]);
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  await expect(toggle).toBeFocused();
});

test("Settings waits for all writes, rolls back refusals and retries the same value", async ({ page }) => {
  const pending = await writes(page);
  await settings(page, "/settings");
  const first = page.getByRole("switch", { name: "React to sleep and lock" });
  const second = page.getByRole("switch", { name: "Find network lights" });
  await expect(first).toBeVisible();
  const original = await first.getAttribute("aria-checked");
  await first.click();
  await expect.poll(() => pending.length).toBe(1);
  await second.click();
  await expect.poll(() => pending.length).toBe(2);
  await reply(pending[1]);
  await expect(page.getByText("Saving...", { exact: true })).toBeVisible();
  await pending[0].fulfill({ status: 422, json: { error: { message: "Rejected setting" } } });
  await expect(first).toHaveAttribute("aria-checked", original);
  await page.getByRole("button", { name: /^Retry saving/ }).click();
  await expect.poll(() => pending.length).toBe(3);
  expect(pending[2].request().postDataJSON()).toBe(pending[0].request().postDataJSON());
  await reply(pending[2], ["session"]);
  await expect(page.getByText("Saved · restart needed")).toBeVisible();
  await first.click();
  await expect.poll(() => pending.length).toBe(4);
  await reply(pending[3], [], false);
  await expect(page.getByText("Unsaved · retrying")).toBeVisible();
});

test("phone audio meters keep their usable width and settings controls have names", async ({ page }) => {
  // Include the long install URL even when this build omits the bridge.
  const driver = {
    descriptor: {
      id: "openrgb", display_name: "OpenRGB Fallback", module_kind: "bridge",
      transports: [{ kind: "bridge", availability: { status: "available" } }],
      capabilities: {
        config: true, discovery: true, pairing: false, output_backend: true,
        protocol_catalog: false, runtime_cache: false, credentials: false,
        presentation: true, controls: false,
      },
      api_schema_version: 3, config_version: 1, default_enabled: false,
    },
    presentation: { label: "OpenRGB Fallback" }, enabled: false, config_key: "drivers.openrgb",
  };
  const note = "Install the rules from https://gitlab.com/CalcProgrammer1/OpenRGB/-/raw/release_candidate_1.0rc3.1/60-openrgb.rules";
  await page.route("**/api/v1/drivers", (route) => route.fulfill({
    json: envelope({ items: [driver], total: 1 }),
  }));
  await page.route("**/api/v1/system/openrgb", (route) => route.fulfill({
    json: envelope({
      compiled: true, enabled: false, platform: "linux", bridge_config: { enabled: false },
      install_hints: [{ command: "sudo apt install openrgb", note }],
      probes: [], permission_checks: [], coverage: [], output_disabled_count: 0,
    }),
  }));
  await settings(page, "/settings");
  await page.getByRole("button", { name: "How to install OpenRGB" }).click();
  await expect(page.getByText(note)).toBeVisible();
  for (const width of [320, 390, 767, 768, 1023, 1024, 1279, 1280, 1440]) {
    await page.setViewportSize({ width, height: 800 });
    const meters = page.getByRole("meter");
    await expect(meters).toHaveCount(4);
    for (const meter of await meters.all()) {
      expect((await meter.boundingBox()).width, `Meter width at ${width}px`).toBeGreaterThan(72);
    }
    const overflow = await page.locator("#section-audio").evaluate((section) => {
      const pane = section.closest(".page-scroll");
      return pane.scrollWidth - pane.clientWidth;
    });
    expect(overflow, `Settings overflow at ${width}px`).toBe(0);
  }
  for (const role of ["switch", "spinbutton", "slider"]) {
    for (const input of await page.getByRole(role).all()) {
      await expect(input).toHaveAccessibleName(/\S/);
    }
  }
});

test("Dashboard keeps Favorites beside or below the preview and preserves panel choices", async ({ page }) => {
  await page.routeWebSocket(/\/api\/v1\/ws(?:\?|$)/, () => {});
  await page.goto(getStack().appOrigin);
  const performance = page.getByRole("heading", { name: "Performance" });
  const favorites = page.getByRole("heading", { name: "Favorites" });
  await expect(favorites).toBeVisible();
  await expect(performance).toHaveCount(0);
  for (const width of [320, 390, 767, 768, 1023, 1024, 1280, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    await expect.poll(async () => {
      const { x, width: w } = await favorites.boundingBox();
      return x >= 0 && x + w <= width;
    }, { message: `Favorites must fit at ${width}px` }).toBe(true);
  }
  await page.getByTitle("Dashboard layout").click();
  const panel = page.getByRole("button", { name: /^Performance\b/ });
  await expect(panel).toHaveAttribute("aria-pressed", "false");
  await panel.click();
  await expect(panel).toHaveAttribute("aria-pressed", "true");
  await expect(performance).toBeVisible();
  await page.reload();
  await expect(performance).toBeVisible();
});

test("nothing on a phone draws over the open Dashboard menu", async ({ page }) => {
  await page.routeWebSocket(/\/api\/v1\/ws(?:\?|$)/, () => {});
  await page.setViewportSize({ width: 390, height: 660 });
  await page.goto(getStack().appOrigin);
  await page.getByTitle("Dashboard layout").click();
  const menu = page.getByRole("group", { name: "Dashboard panels" });
  await expect(menu.getByRole("button", { name: "Reset to default layout" })).toBeInViewport();
  const strangers = () => menu.evaluate((element) => {
    const { left, right, top, bottom } = element.getBoundingClientRect();
    const found = new Set();
    for (let y = top + 8; y < bottom - 8; y += 8) {
      for (let x = left + 8; x < right - 8; x += 16) {
        const hit = document.elementFromPoint(x, y);
        if (!element.contains(hit)) found.add(hit?.textContent.trim().slice(0, 40));
      }
    }
    return [...found];
  });
  await expect.poll(strangers).toEqual([]);
});

const PULSE = {
  id: "44444444-4444-4444-8444-444444444444", name: "Test Pulse",
  description: "A test effect", author: "Tests", category: "ambient",
  source: "native", runnable: true, tags: [], version: "1", audio_reactive: true,
};

/** A zone playing the test effect. */
const pulsing = (id, name, role, enabled, color) => ({
  id, name, role, enabled, color, brightness: 0.7, members: [], layout: { placements: [] },
  layers: [{ ...layer(BASE, PULSE.name), source: { type: "effect", effect_id: PULSE.id } }],
});

const roomOf = (zones) => ({
  id: "33333333-3333-4333-8333-333333333333", name: "Room", kind: "named",
  is_default: false, revision: 8, run_epoch: "0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10", zones,
});

/** The dots in front of an effect card's "Assigned to" words. */
const assignedDots = (assignment) => assignment.locator("xpath=preceding-sibling::*[1]/*");

test("An effect card counts the zones it has no room to dot", async ({ page }) => {
  const names = ["Desk", "Shelf", "Case", "Wall", "Floor", "Door"];
  const scene = roomOf(names.map((name, index) => pulsing(
    `22222222-2222-4222-8222-22222222222${index}`, name, index ? "custom" : "primary", true, "#80ffea",
  )));
  // The daemon's own pause state would add itself to the card's words.
  await page.routeWebSocket(/\/api\/v1\/ws(?:\?|$)/, () => {});
  await page.route("**/api/v1/scene", (route) => route.fulfill({
    json: envelope(scene), headers: daemonHeaders(scene, { fence: true }),
  }));
  await page.route("**/api/v1/effects", (route) => route.fulfill({
    json: envelope({ items: [PULSE], total: 1 }),
  }));
  await page.goto(getStack().appOrigin + "/effects");
  const dots = assignedDots(page.getByText(`Assigned to ${names.join(", ")}`, { exact: true }));
  await expect(dots).toHaveCount(6);
  await expect(dots.nth(4)).toHaveCSS("background-color", "rgb(128, 255, 234)");
  await expect(dots.nth(5)).toHaveText("+1");
});

test("Favorites and phone Browse agree about paused assignments and the target", async ({ page }) => {
  const effect = PULSE;
  const scene = roomOf([
    pulsing(FIRST, "Desk", "primary", true, "#80ffea"),
    pulsing(SECOND, "Theater", "custom", false, "#ff6ac1"),
  ]);
  let socket;
  await page.routeWebSocket(/\/api\/v1\/ws(?:\?|$)/, (route) => { socket = route; });
  await page.route("**/api/v1/scene", (route) => route.fulfill({
    json: envelope(scene), headers: daemonHeaders(scene, { fence: true }),
  }));
  const patches = [];
  const applies = [];
  await page.route(`**/api/v1/scene/zones/${SECOND}`, (route) => {
    const request = route.request();
    patches.push({ method: request.method(), enabled: request.postDataJSON().enabled });
    scene.zones[1].enabled = true;
    scene.revision += 1;
    return route.fulfill({
      json: envelope(scene.zones[1]), headers: daemonHeaders(scene, { fence: true }),
    });
  });
  await page.route(`**/api/v1/effects/${effect.id}/apply`, (route) => {
    applies.push(route.request().postDataJSON().zone);
    return route.fulfill({ json: envelope({
      zone: scene.zones[1], transition: { type: "cut" }, output: { applied: true },
    }) });
  });
  for (const [path, data] of [
    ["effects", { items: [effect], total: 1 }],
    [`effects/${effect.id}`, effect],
    ["library/favorites", { items: [{ effect_id: effect.id }], total: 1 }],
  ]) {
    await page.route(`**/api/v1/${path}`, (route) => route.fulfill({ json: envelope(data) }));
  }
  await page.setViewportSize({ width: 390, height: 844 });
  for (const [index, path] of ["/", "/effects"].entries()) {
    scene.zones[1].enabled = false;
    await page.goto(getStack().appOrigin + path);
    await expect(page.getByText("Assigned to Desk, Theater (paused)")).toBeVisible();
    const target = page.getByTestId("apply-target");
    await expect(target).toContainText("70%");
    const chooser = target.getByRole("combobox");
    await chooser.press("ArrowDown");
    await chooser.press("End");
    await chooser.press("Enter");
    await expect(target).toContainText("Theater (paused)");
    await expect(target.getByRole("button", { name: "Resume", exact: true })).toBeVisible();
    socket.send(JSON.stringify({ type: "event", event: "paused", data: {} }));
    await expect(page.getByText("Assigned to Desk (paused), Theater (paused)")).toBeVisible();
    await expect(target.getByRole("button", { name: "Resume all" })).toBeVisible();
    socket.send(JSON.stringify({ type: "event", event: "resumed", data: {} }));
    await target.getByRole("button", { name: "Resume", exact: true }).tap();
    await expect.poll(() => patches[index]).toEqual({ method: "PATCH", enabled: true });
    const assignment = page.getByText("Assigned to Desk, Theater", { exact: true });
    await expect(assignment).toBeVisible();
    // The active favorite pulses continuously. Hit its visible center as a finger would.
    const card = page.getByRole("button", { name: /Assigned to Desk, Theater/ });
    if (path === "/effects") {
      const dots = assignedDots(assignment);
      await expect(dots).toHaveCount(2);
      await expect(dots.nth(0)).toHaveCSS("background-color", "rgb(128, 255, 234)");
      await expect(dots.nth(1)).toHaveCSS("background-color", "rgb(255, 106, 193)");
    }
    const { x, y, width, height } = await card.boundingBox();
    await page.touchscreen.tap(x + width / 2, y + height / 2);
    await expect.poll(() => applies[index]).toBe(SECOND);
  }
});

async function editSwitchTwice(page) {
  const pending = await writes(page);
  await settings(page, "/settings");
  const toggle = page.getByRole("switch", { name: "React to sleep and lock" });
  await expect(toggle).toBeVisible();
  const original = await toggle.getAttribute("aria-checked");
  await toggle.click();
  await expect.poll(() => pending.length).toBe(1);
  await toggle.click();
  await expect.poll(() => pending.length).toBe(2);
  return { pending, toggle, original };
}

test("a late refusal cannot undo a newer edit to the same switch", async ({ page }) => {
  const { pending, toggle, original } = await editSwitchTwice(page);
  await reply(pending[1]);
  await expect(page.getByText("Saving...", { exact: true })).toBeVisible();
  await pending[0].fulfill({ status: 422, json: { error: { message: "Old value rejected" } } });
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  await expect(toggle).toHaveAttribute("aria-checked", original);
  await expect(page.getByRole("button", { name: /^Retry saving/ })).toHaveCount(0);
});

for (const order of [[0, 1], [1, 0]]) {
  test(`two refused edits restore the confirmed switch value in reply order ${order}`, async ({ page }) => {
    const { pending, toggle, original } = await editSwitchTwice(page);
    for (const index of order) {
      await pending[index].fulfill({ status: 422, json: { error: { message: "Refused" } } });
    }
    await expect(page.getByRole("status").filter({ hasText: "Not saved" })).toBeVisible();
    await expect(toggle).toHaveAttribute("aria-checked", original);
    await page.getByRole("button", { name: /^Retry saving/ }).click();
    await expect.poll(() => pending.length).toBe(3);
    expect(pending[2].request().postDataJSON()).toBe(pending[1].request().postDataJSON());
    await reply(pending[2]);
    await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  });
}

test("a late success confirms the value to restore after a newer edit fails", async ({ page }) => {
  const { pending, toggle } = await editSwitchTwice(page);
  await pending[1].fulfill({ status: 422, json: { error: { message: "Refused" } } });
  await reply(pending[0]);
  await expect(page.getByRole("status").filter({ hasText: "Not saved" })).toBeVisible();
  await expect(toggle).toHaveAttribute("aria-checked", String(pending[0].request().postDataJSON()));
});
