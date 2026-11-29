// @vitest-environment node
import { readFileSync } from "node:fs";
import { afterEach, describe, expect, it, vi } from "vitest";
import config from "../../vite.config";

const proxy = (mode: string) => {
  const c = config({ mode, command: "serve" });
  return { server: c.server?.proxy, preview: c.preview?.proxy };
};

afterEach(() => vi.unstubAllEnvs());

describe("vite config", () => {
  it("demo_mode_config_has_no_proxy", () => {
    vi.stubEnv("VITE_DEMO", undefined);
    expect(proxy("demo")).toEqual({ server: undefined, preview: undefined });
    vi.stubEnv("VITE_DEMO", "1");
    for (const mode of ["demo", "development", "production"]) {
      expect(proxy(mode)).toEqual({ server: undefined, preview: undefined });
    }
  });

  it("keeps today's proxy in other modes", () => {
    for (const flag of [undefined, "0", "true"]) {
      vi.stubEnv("VITE_DEMO", flag);
      expect(proxy("development").server).toEqual({
        "/api": { target: "http://127.0.0.1:8787", changeOrigin: true, ws: true },
        "/auth": { target: "http://127.0.0.1:8787", changeOrigin: true },
      });
    }
  });

  it("keeps the port and the plugin that drops the mock worker from a build", () => {
    const c = config({ mode: "production", command: "build" });
    expect(c.server).toMatchObject({ port: 5173, strictPort: true });
    expect(JSON.stringify(c.plugins)).toContain("drop-mock-worker");
  });

  it("dev:demo sets the flag and the mode", () => {
    const pkg = JSON.parse(readFileSync("package.json", "utf8")) as { scripts: Record<string, string> };
    expect(pkg.scripts["dev:demo"]).toBe("VITE_DEMO=1 vite --mode demo");
  });
});
