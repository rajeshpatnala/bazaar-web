import { queryOptions } from "@tanstack/react-query";
import { api, ApiError, setCsrfToken, unwrap } from "./client";
import { keys } from "./keys";

export const authMeQuery = queryOptions({
  queryKey: keys.authMe,
  queryFn: async () => {
    // Time limit: a hung probe would otherwise block every later one.
    const me = unwrap(await api.GET("/api/v1/auth/me", { signal: AbortSignal.timeout(10_000) }));
    setCsrfToken(me.csrf_token);
    return me;
  },
  staleTime: 60_000,
  networkMode: "always", // a localhost app is never "paused offline"
  // A failed probe is repeated until the server answers, so "cannot reach" clears itself. A 401 is an answer.
  refetchInterval: (q) =>
    q.state.status === "error" &&
    !(q.state.error instanceof ApiError && q.state.error.status === 401)
      ? 5_000
      : false,
});

export const statusQuery = queryOptions({
  queryKey: keys.status,
  queryFn: async () => unwrap(await api.GET("/api/v1/status")),
  refetchInterval: 30_000,
});
