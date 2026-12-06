/** The only readers of demo state are the app shell, `Modal` and `main.tsx`. Feature code has no demo branch. */
export type DemoFlags = { DEV: boolean; VITE_DEMO?: string; VITE_MOCK_API?: string };

/** The one guard. Demo mode exists only in the dev server with `VITE_DEMO` exactly "1". */
export const demoEnabled = (env: DemoFlags): boolean => env.DEV && env.VITE_DEMO === "1";

/** Which request worker to start. Demo wins; the mock worker also needs the dev server. */
export function startMode(env: DemoFlags): "demo" | "mock" | "none" {
  if (demoEnabled(env)) return "demo";
  return env.DEV && env.VITE_MOCK_API === "1" ? "mock" : "none";
}

/**
 * The one socket demo mode lets through unhandled: Vite's own dev socket (HMR), same origin, root path.
 * Everything else, `/api` and `/auth` included, is refused. Pure, so it is tested alone; it imports no msw.
 */
export function isViteDevSocket(url: string | URL, pageOrigin: string): boolean {
  try {
    const page = new URL(pageOrigin);
    if (page.protocol !== "http:" && page.protocol !== "https:") return false;
    const u = new URL(url);
    if (u.protocol !== (page.protocol === "https:" ? "wss:" : "ws:")) return false;
    return u.username === "" && u.password === "" && u.host === page.host && u.pathname === "/";
  } catch {
    return false;
  }
}
