// Acceptance tests for BZ-LIVE slice 45a: what the demo handler list answers (AC-451, 455, 456, 460).
// The demo list replaces the whole handler list here; the test server keeps `onUnhandledFrame: "error"`.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { statusFixture } from "../mocks/handlers";
import { server } from "../mocks/server";
import { demoHandlers } from "./handlers";

type Method = "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS";
/** Slice 45b (AC-463): the demo kill switch refuses an empty body, so these two send what the screens send. */
const bodyFor = async (path: string) => {
  if (path === "/api/v1/killswitch/engage") return JSON.stringify({ reason: "" });
  if (path === "/api/v1/killswitch/release") {
    // Slice 43b (AC-434): the release carries the count of the latest read.
    const read = await fetch(new URL("/api/v1/killswitch", location.origin));
    const { engage_count } = (await read.json()) as { engage_count: string };
    return JSON.stringify({ phrase: "RELEASE KILL SWITCH", engage_count });
  }
  return "{}";
};
/** Slice 45b (AC-458): a preview of an unknown idea is a 404, so "idea-1" stands for a listed demo idea. */
const real = async (path: string) => {
  if (!path.endsWith("/idea-1/paper-preview")) return path;
  const res = await fetch(new URL("/api/v1/ideas", location.origin));
  const { ideas } = (await res.json()) as { ideas: { id: string }[] };
  return path.replace("idea-1", ideas[0]!.id);
};
const call = async (method: Method, path: string) =>
  fetch(new URL(await real(path), location.origin), {
    method,
    ...(["POST", "PUT", "PATCH"].includes(method)
      ? { body: await bodyFor(path), headers: { "Content-Type": "application/json" } }
      : {}),
  });

/** Every route of the generated schema, the provisional UI routes, and server routes outside the schema. */
const KNOWN: [Method, string][] = [
  ["GET", "/api/v1/auth/me"],
  ["GET", "/api/v1/status"],
  ["GET", "/api/v1/overview"],
  ["GET", "/api/v1/ideas"],
  ["POST", "/api/v1/ideas/idea-1/paper-preview"],
  ["POST", "/api/v1/approvals/appr-1/approve"],
  ["GET", "/api/v1/approvals"],
  ["POST", "/api/v1/approvals/appr-1/decision"],
  ["GET", "/api/v1/killswitch"],
  ["POST", "/api/v1/killswitch/engage"],
  ["POST", "/api/v1/killswitch/release"],
  ["GET", "/api/v1/alarms"],
  ["GET", "/api/v1/kite/login-url"],
  ["GET", "/api/v1/kite/callback?status=success&request_token=x"],
  ["GET", "/auth?token=x"],
  ["POST", "/auth/logout"],
];

/** What the screens that exist today need, so demo mode is usable. */
const SCREEN_ROUTES: [Method, string][] = KNOWN.filter(([, p]) =>
  /\/(auth\/me|status|overview|ideas|paper-preview|approve|killswitch|engage|release|alarms)$/.test(
    p,
  ),
);

beforeEach(() => server.resetHandlers(...demoHandlers));
afterEach(() => {
  vi.useRealTimers();
});

describe("slice 45a demo handlers", () => {
  it.each<[Method, string]>([
    ["GET", "/api/v1/nope"],
    ["GET", "/api/v1/orders"],
    ["GET", "/api/v1/positions"],
    ["POST", "/api/v1/orders"],
    ["POST", "/api/v1/status"],
    ["DELETE", "/api/v1/killswitch"],
    ["PUT", "/api/v1/ideas/idea-1"],
    ["PATCH", "/api/v1/approvals/appr-1"],
    ["GET", "/api/v2/status"],
    ["GET", "/api/deep/er/path?x=1"],
    ["GET", "/api"],
    ["GET", "/auth/unknown/path"],
    ["PUT", "/auth"],
    ["DELETE", "/auth/session"],
  ])(
    "ac451 demo_unknown_route_never_passes_through: %s %s is a 501 not_in_demo problem",
    async (method, path) => {
      // A pass-through or an unhandled request is not "mocked" (and an unhandled one rejects the fetch).
      const sources: string[] = [];
      const onMocked = () => sources.push("mocked");
      server.events.on("response:mocked", onMocked);
      try {
        const res = await call(method, path);
        expect(res.status).toBe(501);
        expect(await res.json()).toMatchObject({ status: 501, code: "not_in_demo" });
        expect(sources).toEqual(["mocked"]);
      } finally {
        server.events.removeListener("response:mocked", onMocked);
      }
    },
  );

  it("ac451 the routes today's screens use are answered by the demo set, not refused", async () => {
    for (const [method, path] of SCREEN_ROUTES) {
      const res = await call(method, path);
      expect(res.status, `${method} ${path}`).toBe(200);
    }
  });

  it("ac451 every listed server route gets a demo answer or the not_in_demo refusal", async () => {
    for (const [method, path] of KNOWN) {
      const res = await call(method, path);
      if (res.status < 400) continue;
      expect(res.status, `${method} ${path}`).toBe(501);
      expect((await res.json()).code, `${method} ${path}`).toBe("not_in_demo");
    }
  });

  it("ac455 demo_status_uses_current_time: server_time follows the clock at each request", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    for (const at of ["2031-03-04T05:06:07Z", "2031-03-04T09:45:00Z"]) {
      vi.setSystemTime(new Date(at));
      const body = await (await call("GET", "/api/v1/status")).json();
      expect(
        Math.abs(Date.parse(body.server_time) - Date.parse(at)),
        body.server_time,
      ).toBeLessThan(1_000);
      expect(body).toMatchObject({ mode: "paper", live_enabled: false });
    }
  });

  it("ac456 the demo list leaves the shared mock fixtures unchanged", async () => {
    const before = JSON.stringify(statusFixture);
    for (const [method, path] of SCREEN_ROUTES) await call(method, path);
    expect(JSON.stringify(statusFixture)).toBe(before);
    expect(statusFixture.server_time).toBe("2026-11-19T10:00:00+05:30");
  });

  it("ac460 demo_bodies_have_no_external_url: no body or header points off the dev origin", async () => {
    for (const [method, path] of [...KNOWN, ["GET", "/api/v1/nope"] as [Method, string]]) {
      const res = await call(method, path);
      const body = await res.text();
      const headers = JSON.stringify([...res.headers]);
      expect(body, `${method} ${path} body`).not.toMatch(/(https?|wss?):(\\?\/){2}/i);
      expect(headers, `${method} ${path} headers`).not.toMatch(/(https?|wss?):\/\//i);
    }
  });
});
