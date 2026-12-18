/**
 * Which demo scenario `?demo=` chose. The shell's banner imports this in every build, so it imports nothing.
 * The choice lives in the URL and in this module's memory only.
 */
export const SCENARIOS = [
  "normal",
  "slow",
  "fail",
  "stale",
  "expire",
  "login",
  "unavailable",
] as const;
export type Scenario = (typeof SCENARIOS)[number];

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
