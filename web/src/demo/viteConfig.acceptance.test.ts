// @vitest-environment node
// Acceptance tests for BZ-LIVE slice 45a: dev server config and the dev:demo script (AC-452, 460).
// Vite resolves the real config file with envDir off; no server is started.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { resolveConfig } from "vite";
import { afterEach, describe, expect, it, vi } from "vitest";

const root = process.cwd();

async function load(command: "serve" | "build", mode: string, demo: string) {
  vi.stubEnv("VITE_DEMO", demo);
  return resolveConfig(
    { root, configFile: resolve(root, "vite.config.ts"), envDir: false, mode, logLevel: "silent" },
    command,
  );
}

afterEach(() => {
  vi.unstubAllEnvs();
});

describe("slice 45a vite config", () => {
  it.each([
    ["mode demo with VITE_DEMO=1", "demo", "1"],
    ["mode demo without VITE_DEMO", "demo", ""],
    ["VITE_DEMO=1 in another mode", "development", "1"],
  ])("ac460 demo_mode_config_has_no_proxy: %s", async (_name, mode, flag) => {
    const config = await load("serve", mode, flag);
    // No entry at all, so no /api or /auth forwarding and no websocket upgrade; preview inherits nothing.
    expect(Object.keys(config.server.proxy ?? {})).toEqual([]);
    expect(Object.keys(config.preview.proxy ?? {})).toEqual([]);
    expect(config.server.port).toBe(5173);
    expect(config.server.strictPort).toBe(true);
  });

  it.each([
    ["no flag", ""],
    ["VITE_DEMO=0", "0"],
  ])("ac460 other modes keep today's proxy: %s", async (_name, flag) => {
    const config = await load("serve", "development", flag);
    expect(config.server.proxy).toEqual({
      "/api": { target: "http://127.0.0.1:8787", changeOrigin: true, ws: true },
      "/auth": { target: "http://127.0.0.1:8787", changeOrigin: true },
    });
  });

  it("ac460 demo_mode_config_has_no_proxy: dev:demo runs vite in demo mode with the flag, without the mock flag", () => {
    const pkg = JSON.parse(readFileSync(resolve(root, "package.json"), "utf8"));
    expect(pkg.scripts["dev:demo"]).toMatch(/^VITE_DEMO=1 vite --mode demo(\s|$)/);
    expect(pkg.scripts["dev:demo"]).not.toMatch(/VITE_MOCK_API|--host/);
    for (const [name, script] of Object.entries<string>(pkg.scripts)) {
      if (name !== "dev:demo") expect(script, name).not.toContain("VITE_DEMO");
    }
  });

  it("ac452 demo_disabled_outside_dev: the build keeps the drop-mock-worker plugin", async () => {
    const config = await load("build", "production", "");
    expect(config.plugins.map((p) => p.name)).toContain("drop-mock-worker");
  });
});
