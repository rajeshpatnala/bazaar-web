/**
 * Demo scenarios: they shape what the demo handlers answer; no feature code knows about them.
 * Only the demo worker loads this module; the choice itself is in `scenarioChoice.ts`.
 */
import { delay, getResponse, HttpHandler, http, HttpResponse, type RequestHandler } from "msw";
import type { components } from "../api/schema";
import { problemFixture } from "../mocks/handlers";
import { demoIdeasLogin, demoIdeasNoScan } from "./samples/ideas";
import { demoOverviewLogin } from "./samples/overview";
import type { Scenario } from "./scenarioChoice";

export { activeScenario, parseScenario, SCENARIOS, switchScenario } from "./scenarioChoice";
export type { Scenario };

const SLOW_MS = 3_000;
const STALE_MS = 20 * 60_000;
const EXPIRE_MS = 15_000;

const EVERY_PATH = ["/api", "/api/*", "/auth", "/auth/*"];
const isCatchAll = (h: RequestHandler) =>
  h instanceof HttpHandler && EVERY_PATH.includes(String(h.info.path));
const timeFromNow = (ms: number) => new Date(Date.now() + ms).toISOString();

type Reviver = (key: string, value: unknown) => unknown;

/** Rewrite named fields of a JSON answer, at any depth. A field that is not there is never added. */
async function rewrite(res: Response, field: Reviver) {
  if (!res.headers.get("content-type")?.includes("json")) return res;
  const headers = new Headers(res.headers);
  headers.delete("content-length");
  const body = JSON.parse(await res.clone().text(), field);
  return HttpResponse.json(body, { status: res.status, headers });
}

/** The reason of the delayed idea's own preview (a test ties the two). */
const DELAYED_REASON = "Data freshness (G15): the price data is delayed.";

/** Stale data is never approvable: a gate verdict that came with it becomes a block. */
const stale: Reviver = (key, value) => {
  if (key === "as_of" && typeof value === "string") return timeFromNow(-STALE_MS);
  if (key === "data_delayed" && typeof value === "boolean") return true;
  const gate = value as { verdict?: unknown } | null;
  if (key !== "gate" || typeof gate?.verdict !== "string") return value;
  return { ...gate, verdict: "block", reasons: [DELAYED_REASON] };
};

/** A preview gets a fresh expiry each time; a listed row (it has an `id`) keeps its first one. */
function expiry(): Reviver {
  const firstSeen = new Map<string, string>();
  return (key, value) => {
    if (key === "expires_at" && typeof value === "string") return timeFromNow(EXPIRE_MS);
    const row = value as { id?: unknown; expires_at?: unknown } | null;
    if (typeof row?.id !== "string" || typeof row.expires_at !== "string") return value;
    const kept = firstSeen.get(row.id) ?? row.expires_at;
    firstSeen.set(row.id, kept);
    return { ...row, expires_at: kept };
  };
}

/** The scenario goes in front of the whole list, so handlers added to the list later are covered too. */
export function applyScenario(scenario: Scenario, handlers: RequestHandler[]): RequestHandler[] {
  if (scenario === "normal") return handlers;
  // These two replace only the ideas and overview bodies; every other route answers as normal.
  if (scenario === "login")
    return [
      http.get("/api/v1/ideas", () => HttpResponse.json(demoIdeasLogin())),
      http.get("/api/v1/overview", () => HttpResponse.json(demoOverviewLogin())),
      ...handlers,
    ];
  if (scenario === "unavailable")
    return [http.get("/api/v1/ideas", () => HttpResponse.json(demoIdeasNoScan())), ...handlers];
  const known = handlers.filter((h) => !isCatchAll(h));
  const field = scenario === "expire" ? expiry() : stale;
  const answer = async ({ request }: { request: Request }) => {
    // Returning nothing hands the request on to the list, which ends in the 501 catch-all.
    if (scenario === "slow") return void (await delay(SLOW_MS));
    if (scenario !== "fail") {
      const res = await getResponse(handlers, request.clone());
      return res && rewrite(res, field);
    }
    const { pathname } = new URL(request.url);
    if (!/^\/api(\/|$)/.test(pathname)) return;
    if (request.method === "GET" && pathname === "/api/v1/auth/me") return;
    // Only asks whether a route exists; no resolver runs, so a failed write changes no demo state.
    const matches = await Promise.all(known.map((h) => h.test({ request: request.clone() })));
    if (!matches.includes(true)) return;
    return HttpResponse.json<components["schemas"]["Problem"]>(
      {
        ...problemFixture(503, "demo_unavailable"),
        detail: "Demo scenario: the server is unavailable. Nothing was sent to the app's server.",
      },
      { status: 503, headers: { "Content-Type": "application/problem+json" } },
    );
  };
  return [...EVERY_PATH.map((path) => http.all(path, answer)), ...handlers];
}
