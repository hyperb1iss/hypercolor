import { test, expect } from "@playwright/test";

import { createApi, getStack, readEnvelope, readJson, uniqueName } from "./helpers.mjs";

const initializeBody = {
  jsonrpc: "2.0",
  id: 1,
  method: "initialize",
  params: {
    protocolVersion: "2025-03-26",
    capabilities: {},
    clientInfo: {
      name: "hypercolor-e2e",
      version: "1.0.0",
    },
  },
};

test("mcp http surface initializes, lists tools/resources, and serves state", async ({
  playwright,
}) => {
  const api = await createApi(playwright);
  const stack = getStack();

  try {
    const initialize = await api.post(`${stack.apiOrigin}/mcp`, {
      headers: {
        accept: "application/json, text/event-stream",
        "content-type": "application/json",
      },
      data: initializeBody,
    });
    expect(initialize.ok()).toBeTruthy();
    const initPayload = await readJson(initialize);
    expect(initPayload.result.protocolVersion).toBeTruthy();

    const tools = await api.post(`${stack.apiOrigin}/mcp`, {
      headers: {
        accept: "application/json, text/event-stream",
        "content-type": "application/json",
      },
      data: {
        jsonrpc: "2.0",
        id: 2,
        method: "tools/list",
      },
    });
    const toolsPayload = await readJson(tools);
    expect(toolsPayload.result.tools.some((tool) => tool.name === "get_status")).toBe(true);

    const callTool = await api.post(`${stack.apiOrigin}/mcp`, {
      headers: {
        accept: "application/json, text/event-stream",
        "content-type": "application/json",
      },
      data: {
        jsonrpc: "2.0",
        id: 3,
        method: "tools/call",
        params: {
          name: "get_status",
          arguments: {},
        },
      },
    });
    const callPayload = await readJson(callTool);
    expect(callPayload.result).toBeTruthy();

    const resources = await api.post(`${stack.apiOrigin}/mcp`, {
      headers: {
        accept: "application/json, text/event-stream",
        "content-type": "application/json",
      },
      data: {
        jsonrpc: "2.0",
        id: 4,
        method: "resources/list",
      },
    });
    const resourcesPayload = await readJson(resources);
    expect(resourcesPayload.result.resources.some((item) => item.uri === "hypercolor://state")).toBe(
      true,
    );

    const readResource = await api.post(`${stack.apiOrigin}/mcp`, {
      headers: {
        accept: "application/json, text/event-stream",
        "content-type": "application/json",
      },
      data: {
        jsonrpc: "2.0",
        id: 5,
        method: "resources/read",
        params: {
          uri: "hypercolor://state",
        },
      },
    });
    const resourcePayload = await readJson(readResource);
    expect(resourcePayload.result.contents.length).toBeGreaterThan(0);
  } finally {
    await api.dispose();
  }
});

test("an agent previews, applies and releases its own look without resuming global output", async ({
  playwright,
}) => {
  const api = await createApi(playwright);
  let id = 0;
  const call = async (name, args) => {
    const response = await api.post("/mcp", {
      headers: { accept: "application/json, text/event-stream" },
      data: {
        jsonrpc: "2.0",
        id: ++id,
        method: "tools/call",
        params: { name, arguments: args },
      },
    });
    const { result, error } = await readJson(response);
    expect(error).toBeUndefined();
    expect(result.isError, JSON.stringify(result.structuredContent)).not.toBe(true);
    return result.structuredContent;
  };

  const zones = [];
  const saved = [];
  const live = async () => readEnvelope(await api.get("/api/v1/scene"));
  const power = async () => (await readEnvelope(await api.get("/api/v1/output"))).power;
  let originalPower;
  try {
    originalPower = await power();
    for (const label of ["Hall", "Library"]) {
      const zone = await readEnvelope(
        await api.post("/api/v1/scene/zones", { data: { name: uniqueName(label) } }),
      );
      zones.push(zone.id);
    }
    const [hall, library] = zones;
    await call("set_output_power", { state: "paused" });
    const before = await live();
    const applied = await call("set_color", {
      zone: hall,
      color: "#ff8040",
      zone_brightness: 25,
      enabled: true,
    });
    expect(applied.global_state).toBe("paused");
    const inspection = await call("inspect_zone", { zone: hall });
    expect(inspection.revision).toBe(before.revision + 1);
    expect(applied.zone).not.toHaveProperty("members");
    expect(applied.zone).not.toHaveProperty("layout");
    const { members, layout, ...compact } = inspection.zone;
    expect(compact).toEqual(applied.zone);
    const detailed = await call("set_color", {
      zone: hall,
      color: "#ff8040",
      include: ["members", "layout"],
    });
    expect(detailed.zone.members).toEqual(members);
    expect(detailed.zone.layout ?? null).toEqual(layout);
    expect(inspection.zone).toMatchObject({ enabled: true, brightness: 0.25 });
    expect(inspection.global_output.power).toBe("paused");

    const baseline = await live();
    const recipe = {
      name: uniqueName("Evening"),
      mutation_mode: "live",
      palette: { reading: "#ff8844" },
      zones: [
        { zone: hall, brightness: 10 },
        { zone: library, role: "reading", brightness: 50, enabled: true },
      ],
    };
    const plan = await call("compose_scene", recipe);
    expect(plan.preview).toBe(true);
    expect(plan.scene_id).toBeUndefined();
    expect(plan.cleanup_token).toBeUndefined();
    expect(plan.zones.map((zone) => zone.id)).toEqual(zones);
    expect(await live()).toEqual(baseline);

    const evening = await call("compose_scene", {
      ...recipe,
      preview: false,
      revision: plan.revision,
      run_epoch: plan.run_epoch,
    });
    saved.push(evening.scene_id);
    expect(evening.zones).toEqual(plan.zones);
    expect((await live()).zones).toEqual(baseline.zones);
    await call("activate_scene", {
      name: evening.scene_id,
      revision: evening.revision,
      run_epoch: evening.run_epoch,
    });
    const reading = await call("snapshot_scene", { name: uniqueName("Reading"), zones: [library] });
    saved.push(reading.id);
    expect(reading.covers).toEqual([library]);
    await call("activate_scene", { name: reading.id });
    await call("deactivate_scene", { name: evening.scene_id });

    const restored = await live();
    const outsideLibrary = (scene) => scene.zones.filter((zone) => zone.id !== library);
    expect(outsideLibrary(restored)).toEqual(outsideLibrary(baseline));
    expect(restored.zones.find((zone) => zone.id === library)).toMatchObject({
      scene: { id: reading.id },
      brightness: 0.5,
      layers: [{ source: { type: "color_fill" } }],
    });
    await call("deactivate_scene", { name: reading.id });
    expect((await live()).zones).toEqual(baseline.zones);
    expect(await power()).toBe("paused");
    for (const { cleanup_token } of [reading, evening]) {
      const removed = await call("cleanup", { cleanup_token });
      expect(removed.removed_id).toBe(saved.pop());
    }
  } finally {
    try {
      for (const scene of saved.reverse()) {
        await expect.soft(await api.delete(`/api/v1/scenes/${scene}`)).toBeOK();
      }
      for (const zone of zones) {
        await expect.soft(await api.delete(`/api/v1/scene/zones/${zone}`)).toBeOK();
      }
      if (originalPower) {
        await readEnvelope(await api.patch("/api/v1/output", { data: { power: originalPower } }));
      }
    } finally {
      await api.dispose();
    }
  }
});
