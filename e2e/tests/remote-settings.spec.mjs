import { expect, test } from "@playwright/test";

import { daemonHeaders, getStack } from "./helpers.mjs";
import { openRemote, refused } from "./remote-bridge-fixture.mjs";
import { BASE, FIRST, layer } from "./studio-history-fixture.mjs";

const CONFIG_SECTIONS = [
  "audio", "capture", "input", "session", "discovery", "network", "rendering", "developer",
];
const LOCKED = "Change these on the installation itself.";
/** Buttons in those sections that write no config. */
const NOT_A_SETTING = /^(?:Check again|Choose)$/;

const envelope = (data) => ({
  data, meta: { api_version: "v1", request_id: "remote", timestamp: "2026-12-28T00:00:00Z" },
});

const DRIVER = {
  descriptor: {
    id: "nanoleaf", display_name: "Nanoleaf", module_kind: "network",
    transports: [{ kind: "network", availability: { status: "available" } }],
    capabilities: {
      config: true, discovery: true, pairing: true, output_backend: true,
      protocol_catalog: false, runtime_cache: false, credentials: true,
      presentation: true, controls: false,
    },
    api_schema_version: 3, config_version: 1, default_enabled: true,
  },
  presentation: { label: "Nanoleaf" }, enabled: true, config_key: "drivers.nanoleaf",
};

/** Serve the harness daemon's config with `change` made to it. */
async function changeConfig(page, change) {
  const response = await page.request.get(`${getStack().appOrigin}/api/v1/config`);
  const { data } = await response.json();
  change(data);
  await page.route("**/api/v1/config", (route) => route.fulfill({ json: envelope(data) }));
}

/** Every control in a section that would write config, folded ones included. */
async function settingControls(section) {
  const folded = section.getByRole("button", { expanded: false });
  while (await folded.count()) await folded.first().click();
  const controls = [];
  for (const role of ["switch", "combobox", "slider", "spinbutton", "textbox", "radio"]) {
    controls.push(...await section.getByRole(role).all());
  }
  for (const button of await section.locator("button:not([aria-expanded], [role])").all()) {
    if (!NOT_A_SETTING.test((await button.innerText()).trim())) controls.push(button);
  }
  return controls;
}

test("Settings in a remote session shows its values, locks them, and says where they change", async ({ page }) => {
  await page.route("**/api/v1/drivers", (route) => route.fulfill({
    json: envelope({ items: [DRIVER], total: 1 }),
  }));
  await openRemote(page, "/settings");
  for (const id of CONFIG_SECTIONS) {
    const section = page.locator(`#section-${id}`);
    await expect(section.getByRole("note"), id).toHaveText(LOCKED);
    const controls = await settingControls(section);
    expect(controls.length, id).toBeGreaterThan(0);
    for (const control of controls) await expect(control).toBeDisabled();
  }
  await expect(page.getByRole("switch", { name: "Nanoleaf" })).toBeChecked();
  await expect(page.getByRole("spinbutton", { name: "Port" })).toHaveValue(/^\d+$/);
  // An app that embeds this page may offer the download, but never an import.
  await expect(page.locator("#section-backups").getByRole("note"))
    .toHaveText(/^\s*(?:Manage backup files|Import backups) on the installation itself\.$/);
  await expect(page.getByRole("button", { name: /^Reset / })).toHaveCount(0);
  await expect(page.getByTitle(/^Locked in this browser/)).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveCount(0);

  // The theme is this browser's own.
  const theme = page.locator("#section-appearance");
  await expect(theme.getByRole("note")).toHaveCount(0);
  await expect(theme.getByRole("radio").or(theme.getByRole("button")).first()).toBeEnabled();
  expect(await refused(page)).toEqual([]);
});

test("a settings search in a remote session keeps saying where the found setting changes", async ({ page }) => {
  await openRemote(page, "/settings");
  await page.locator("#page-search-input").fill("frame rate");
  await expect(page.locator("#section-rendering").getByRole("note")).toBeVisible();
  await expect(page.locator("#section-network")).toBeHidden();
});

test("what to mirror can still be chosen in a remote session", async ({ page }) => {
  await changeConfig(page, (config) => { config.capture.enabled = true; });
  await page.route("**/api/v1/capture/monitors", (route) => route.fulfill({
    json: envelope({ items: [], total: 0 }),
  }));
  const chosen = [];
  await page.route("**/api/v1/capture/source", (route) => {
    chosen.push(route.request().method());
    return route.fulfill({ json: envelope({}) });
  });
  await openRemote(page, "/settings");
  const section = page.locator("#section-capture");
  await expect(section.getByRole("note"))
    .toHaveText("Choose what to mirror here. Change the rest on the installation itself.");
  await expect(section.getByRole("switch", { name: "Screen capture" })).toBeDisabled();
  await section.getByRole("button", { name: "Choose" }).click();
  await expect.poll(() => chosen).toEqual(["PUT"]);
  expect(await refused(page)).toEqual([]);
});

test("macOS permissions can't be asked for in a remote session", async ({ page }) => {
  const response = await page.request.get(`${getStack().appOrigin}/api/v1/system`);
  const system = await response.json();
  system.data.status.input.sources = ["screen", "interaction"].map((kind) => ({
    source_id: kind, kind, backend: "macos", configured: true, consented: true, demanded: false,
    active_consumer_count: 0, state: "starting", freshness: "awaiting_sample",
    source_graph_generation: 1, session_generation: 1, resource_count: 0,
    denied_resource_count: 0, retired: false,
    action_issue: { code: "authorization_required", message: "Permission needed", retryable: true },
  }));
  await page.route("**/api/v1/system", (route) => route.fulfill({ json: system }));
  await changeConfig(page, (config) => {
    config.capture.enabled = true;
    config.input.enabled = true;
  });
  await openRemote(page, "/settings");
  for (const id of ["capture", "input"]) {
    await expect(page.locator(`#section-${id}`).getByRole("button", { name: "Allow" })).toBeDisabled();
  }
  expect(await refused(page)).toEqual([]);
});

/** One zone playing an effect that reacts to sound, the screen, and typing. */
async function playReactiveEffect(page, { audio }) {
  const effect = {
    id: "44444444-4444-4444-8444-444444444444", name: "Test Pulse", description: "A test effect",
    author: "Tests", category: "ambient", source: "native", runnable: true, version: "1",
    tags: ["screen-reactive"], audio_reactive: true, input_reactive: true,
    capabilities: { audio_reactive: true, screen_reactive: true, input_reactive: true },
    controls: [],
  };
  const scene = {
    id: "33333333-3333-4333-8333-333333333333", name: "Room", kind: "named", is_default: false,
    revision: 8, run_epoch: "0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10",
    zones: [{
      id: FIRST, name: "Desk", role: "primary", enabled: true, brightness: 1, members: [],
      layout: { placements: [] },
      layers: [{ ...layer(BASE, effect.name), source: { type: "effect", effect_id: effect.id } }],
    }],
  };
  await page.routeWebSocket(/\/api\/v1\/ws(?:\?|$)/, () => {});
  await page.route("**/api/v1/scene", (route) => route.fulfill({
    json: envelope(scene), headers: daemonHeaders(scene, { fence: true }),
  }));
  await page.route("**/api/v1/effects", (route) => route.fulfill({
    json: envelope({ items: [effect], total: 1 }),
  }));
  await page.route(`**/api/v1/effects/${effect.id}`, (route) => route.fulfill({ json: envelope(effect) }));
  await changeConfig(page, (config) => {
    config.audio.enabled = audio;
    config.capture.saturation = 1.35;
  });
  await page.setViewportSize({ width: 1440, height: 900 });
}

for (const [audio, name] of [
  [true, "Audio is on. Change this on the installation itself."],
  [false, "Audio is off. Change this on the installation itself."],
]) {
  test(`in a remote session the effect page leaves input, capture, and audio ${audio ? "on" : "off"} alone`, async ({ page }) => {
    await playReactiveEffect(page, { audio });
    await openRemote(page, "/effects");

    await expect(page.getByText("Turn on keyboard and mouse access on the installation itself to let it respond."))
      .toBeVisible();
    await expect(page.getByRole("button", { name: "Enable input access" })).toHaveCount(0);

    const capture = page.getByRole("group", { name: "Screen capture" });
    await expect(capture).toContainText(LOCKED);
    const saturation = capture.getByRole("slider", { name: "Saturation" });
    await expect(saturation).toBeDisabled();
    await expect(saturation).toHaveValue("1.35");
    for (const button of await capture.getByRole("button").all()) await expect(button).toBeDisabled();

    await expect(page.getByRole("button", { name, exact: true })).toBeDisabled();
    expect(await refused(page)).toEqual([]);
  });
}

test("the same pages opened locally keep their controls", async ({ page }) => {
  await playReactiveEffect(page, { audio: true });
  await page.goto(`${getStack().appOrigin}/effects`, { waitUntil: "domcontentloaded" });
  await expect(page.getByRole("button", { name: "Disable audio" })).toBeEnabled();
  await expect(page.getByRole("button", { name: "Enable input access" })).toBeEnabled();
  await page.goto(`${getStack().appOrigin}/settings`, { waitUntil: "domcontentloaded" });
  const port = page.getByRole("spinbutton", { name: "Port" });
  await page.locator("#section-network").getByRole("button", { name: /advanced/i }).click();
  await expect(port).toBeEnabled();
  await expect(page.getByRole("button", { name: "Reset Network to defaults" })).toBeEnabled();
  await expect(page.getByText(/on the installation itself/)).toHaveCount(0);
});

test("a value being typed is dropped when its setting turns out to be locked", async ({ page }) => {
  await playReactiveEffect(page, { audio: true });
  const writes = [];
  page.on("request", (request) => {
    if (request.method() !== "GET" && /\/api\/v1\/config\b/.test(request.url())) {
      writes.push(`${request.method()} ${request.url()}`);
    }
  });
  let answer;
  const answered = new Promise((resolve) => { answer = resolve; });
  await page.route("**/api/v1/config/schema", async (route) => {
    await answered;
    await route.continue();
  });
  await page.goto(`${getStack().appOrigin}/effects`, { waitUntil: "domcontentloaded" });

  const capture = page.getByRole("group", { name: "Screen capture" });
  await capture.getByRole("button", { name: "Saturation: 1.35" }).click();
  const entry = capture.getByRole("textbox", { name: "Saturation value" });
  await entry.fill("0.5");
  answer();
  await expect(capture).toContainText("Locked in this browser.");
  await expect(entry).toHaveCount(0);
  await expect(capture.getByRole("button", { name: "Saturation: 1.35" })).toBeDisabled();
  expect(writes).toEqual([]);
});
