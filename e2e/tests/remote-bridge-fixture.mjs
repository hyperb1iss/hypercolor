import { getStack } from "./helpers.mjs";

const INSTALLATION = "018f4c36-4a44-7cc9-9f57-0d2e9224d2f1";

/**
 * Open `path` the way a Remote session shows it. The page finds the bridge
 * the Hypercolor+ web app installs, stood in for by one that passes reads,
 * the socket, and every other request to the harness daemon. Like Remote,
 * it refuses to write config; `refused` lists what the page asked for
 * anyway.
 */
export async function openRemote(page, path) {
  await page.addInitScript((daemonId) => {
    window.refused = [];
    window.__HYPERCOLOR_REMOTE__ = {
      contract: { min: 1, max: 1 },
      daemonId,
      mount: `/remote/${daemonId}`,
      async request({ method, path, headers, body, signal }) {
        if (method !== "GET" && /^\/api\/v1\/(?:config|(?:capture|input)\/authorize)\b/.test(path)) {
          window.refused.push(`${method} ${path}`);
          return {
            status: 403,
            headers: [["content-type", "application/json"]],
            body: new Response(JSON.stringify({
              error: { code: "remote_path_not_allowed", message: "Not available over Remote" },
            })).body,
          };
        }
        const response = await fetch(path, {
          method, headers, signal,
          // Every request brings a body stream, and fetch refuses one on a read.
          body: method === "GET" ? undefined : await new Response(body).arrayBuffer(),
        });
        return { status: response.status, headers: [...response.headers], body: response.body };
      },
      openSocket(path) {
        const socket = new WebSocket(`${location.origin.replace("http", "ws")}${path}`, "hypercolor-v1");
        socket.binaryType = "arraybuffer";
        const bridged = {
          send: (value) => socket.send(value),
          close: () => socket.close(),
        };
        socket.onopen = () => bridged.onopen?.();
        socket.onerror = () => bridged.onerror?.();
        socket.onclose = ({ code, reason }) => bridged.onclose?.({ code, reason });
        socket.onmessage = ({ data }) => bridged.onmessage?.(
          typeof data === "string" ? data : new Uint8Array(data),
        );
        return bridged;
      },
      ready() {},
      fatal(code) { throw new Error(`Remote refused to start: ${code}`); },
    };
  }, INSTALLATION);
  await page.goto(`${getStack().appOrigin}/remote/${INSTALLATION}${path}`, { waitUntil: "domcontentloaded" });
}

export const refused = (page) => page.evaluate(() => window.refused);
