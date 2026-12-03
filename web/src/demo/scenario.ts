/**
 * Demo scenarios, chosen by `?demo=`. They shape what the demo handlers answer; no feature code knows about them.
 * The choice lives in the URL and in this module's memory only.
 */
import { delay, getResponse, HttpHandler, http, HttpResponse, type RequestHandler } from "msw";
import type { components } from "../api/schema";
import { problemFixture } from "../mocks/handlers";

export const SCENARIOS = ["normal", "slow", "fail", "stale", "expire"] as const;
export type Scenario = (typeof SCENARIOS)[number];

const SLOW_MS = 3_000;
const STALE_MS = 20 * 60_000;
const EXPIRE_MS = 15_000;

/** Exact match only. Empty, unrecognised or repeated is normal and flagged; the raw value is not kept. */
export function parseScenario(search: string): { scenario: Scenario; unknown: boolean } {
  const values = new URLSearchParams(search).getAll("demo");
  const found = values.length === 1 ? SCENARIOS.find((s) => s === values[0]) : undefined;
  return { scenario: found ?? "normal", unknown: values.length > 0 && !found };
}

let active: ReturnType<typeof parseScenario> | undefined;
/** Parsed at the first call (the worker start) and kept: navigating inside the app drops the query. */
export const activeScenario = () => (active ??= parseScenario(window.location.search));

/** Put the choice in the URL and reload, so that all demo state starts again. */
export function switchScenario(next: string, page: Pick<Window, "location" | "history"> = window) {
  const url = new URL(page.location.href);
  url.searchParams.set("demo", next);
  page.history.replaceState(page.history.state, "", url);
  page.location.reload();
}

const EVERY_PATH = ["/api", "/api/*", "/auth", "/auth/*"];
const isCatchAll = (h: RequestHandler) =>
  h instanceof HttpHandler && EVERY_PATH.includes(String(h.info.path));
const timeFromNow = (ms: number) => new Date(Date.now() + ms).toISOString();

/** Rewrite named fields of a JSON answer, at any depth. A field that is not there is never added. */
async function rewrite(res: Response, field: (key: string, value: unknown) => unknown) {
  if (!res.headers.get("content-type")?.includes("json")) return res;
  const headers = new Headers(res.headers);
  headers.delete("content-length");
  const body = JSON.parse(await res.clone().text(), field);
  return HttpResponse.json(body, { status: res.status, headers });
}

const FIELDS = {
  stale: (key: string, value: unknown) => {
    if (key === "as_of" && typeof value === "string") return timeFromNow(-STALE_MS);
    if (key === "data_delayed" && typeof value === "boolean") return true;
    return value;
  },
  expire: (key: string, value: unknown) =>
    key === "expires_at" && typeof value === "string" ? timeFromNow(EXPIRE_MS) : value,
};

/** The scenario goes in front of the whole list, so handlers added to the list later are covered too. */
export function applyScenario(scenario: Scenario, handlers: RequestHandler[]): RequestHandler[] {
  if (scenario === "normal") return handlers;
  const known = handlers.filter((h) => !isCatchAll(h));
  const answer = async ({ request }: { request: Request }) => {
    // Returning nothing hands the request on to the list, which ends in the 501 catch-all.
    if (scenario === "slow") return void (await delay(SLOW_MS));
    if (scenario !== "fail") {
      const res = await getResponse(handlers, request.clone());
      return res && rewrite(res, FIELDS[scenario]);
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
