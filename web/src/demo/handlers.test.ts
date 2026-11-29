import { getResponse } from "msw";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { apiJson, ApiError, setCsrfToken } from "../api/client";
import { statusFixture } from "../mocks/handlers";
import { server } from "../mocks/server";
import { demoHandlers } from "./handlers";

/** Every route the demo set knows, as the app calls it. */
const KNOWN: [string, string][] = [
  ["GET", "/api/v1/auth/me"],
  ["GET", "/api/v1/status"],
  ["GET", "/api/v1/ideas"],
  ["GET", "/api/v1/overview"],
  ["POST", "/api/v1/ideas/idea-1/paper-preview"],
  ["POST", "/api/v1/approvals/appr-1/approve"],
  ["GET", "/api/v1/killswitch"],
  ["POST", "/api/v1/killswitch/engage"],
  ["POST", "/api/v1/killswitch/release"],
  ["GET", "/api/v1/alarms"],
];

const UNKNOWN: [string, string][] = [
  ["GET", "/api"],
  ["GET", "/api/v1/positions"],
  ["POST", "/api/v1/orders"],
  ["DELETE", "/api/v1/killswitch"],
  ["POST", "/api/v1/status"],
  ["GET", "/api/v1/kite/callback?request_token=x"],
  ["GET", "/api/v1/export.json"], // looks like an asset: MSW's "error" setting alone would let it through
  ["GET", "/auth"],
  ["GET", "/auth/login-url"],
  ["POST", "/auth/logout"],
];

const ask = (method: string, path: string) =>
  getResponse(demoHandlers, new Request(new URL(path, location.origin), { method }), { baseUrl: location.origin });

describe("demo handlers", () => {
  beforeEach(() => server.resetHandlers(...demoHandlers));

  it.each(UNKNOWN)("demo_unknown_route_never_passes_through: %s %s", async (method, path) => {
    const res = await fetch(new URL(path, location.origin), { method });
    expect(res.status).toBe(501);
    expect(res.headers.get("content-type")).toContain("json");
    expect(await res.json()).toMatchObject({ code: "not_in_demo", status: 501 });
  });

  it("an unknown call reaches the screens as a refusal that says nothing was sent", async () => {
    setCsrfToken("test-csrf");
    try {
      const err = await apiJson("/api/v1/orders", { method: "POST", body: {} }).catch((e: unknown) => e);
      expect(err).toBeInstanceOf(ApiError);
      expect(err).toMatchObject({ status: 501, code: "not_in_demo" });
      expect((err as ApiError).message).toBe("This is not part of the demo. Nothing was sent to the app's server.");
    } finally {
      setCsrfToken(null);
    }
  });

  it.each(KNOWN)("answers %s %s itself", async (method, path) => {
    const res = await ask(method, path);
    expect(res?.status).toBe(200);
  });

  it("demo_status_uses_current_time", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      for (const now of ["2027-03-01T04:00:00.000Z", "2027-03-01T04:05:00.000Z"]) {
        vi.setSystemTime(new Date(now));
        const res = await ask("GET", "/api/v1/status");
        expect(await res!.json()).toEqual({ ...statusFixture, server_time: now });
      }
    } finally {
      vi.useRealTimers();
    }
    expect(statusFixture.server_time).toBe("2026-11-19T10:00:00+05:30"); // the mock is not edited
  });

  it("demo_bodies_have_no_external_url", async () => {
    for (const [method, path] of [...KNOWN, ...UNKNOWN]) {
      const res = await ask(method, path);
      const text = `${await res!.text()} ${JSON.stringify([...res!.headers])}`;
      expect(text).not.toMatch(/(https?|wss?):\/\//i);
    }
  });
});
