import { queryOptions, useMutation, useQueryClient } from "@tanstack/react-query";
import { useRef } from "react";
import { api, ApiError, unwrap } from "../../api/client";
import { keys } from "../../api/keys";
import type { components } from "../../api/schema";

export type KillSwitch = components["schemas"]["KillSwitchDto"];
export type Alarm = components["schemas"]["AlarmDto"];

export const TIMEOUT_MS = 10_000;
export const POLL_MS = 5_000;

const isObj = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null;

const isKillSwitch = (v: unknown): v is KillSwitch =>
  isObj(v) &&
  typeof v.engaged === "boolean" &&
  typeof v.readable === "boolean" &&
  typeof v.latched === "boolean" &&
  typeof v.engage_count === "string" &&
  v.engage_count !== "" && // a release must send the value it read
  (v.reason === undefined || v.reason === null || typeof v.reason === "string");

const isAlarm = (v: unknown): v is Alarm =>
  isObj(v) && typeof v.code === "string" && typeof v.message === "string" && typeof v.since === "string";

type Polled = { state: { error: unknown } };
const loggedOut = (q: Polled) => q.state.error instanceof ApiError && q.state.error.status === 401;

/** A localhost app is never "paused offline". A hidden tab keeps polling, so an old answer is not shown on return. */
const live = {
  networkMode: "always",
  staleTime: 0,
  refetchInterval: (q: Polled) => (loggedOut(q) ? false : POLL_MS),
  refetchIntervalInBackground: true,
  refetchOnWindowFocus: (q: Polled) => !loggedOut(q),
} as const;

const bounded = (signal: AbortSignal) => AbortSignal.any([signal, AbortSignal.timeout(TIMEOUT_MS)]);
const badShape = () => new ApiError(0, "bad_shape", "Unexpected answer from the server.");

export const killSwitchQuery = queryOptions({
  queryKey: keys.killSwitch,
  queryFn: async ({ signal }) => {
    const data: unknown = unwrap(await api.GET("/api/v1/killswitch", { signal: bounded(signal) }));
    if (!isKillSwitch(data)) throw badShape();
    return data;
  },
  ...live,
});

export const alarmsQuery = queryOptions({
  queryKey: keys.alarms,
  queryFn: async ({ signal }) => {
    const data: unknown = unwrap(await api.GET("/api/v1/alarms", { signal: bounded(signal) }));
    if (!Array.isArray(data) || !data.every(isAlarm)) throw badShape();
    return data;
  },
  ...live,
});

/** The POST reply is never shown as the state: success or failure, the cache is cleared and read again. */
function useKillSwitchWrite<T>(send: (input: T) => Promise<unknown>) {
  const client = useQueryClient();
  return useMutation({
    mutationKey: keys.killSwitch, // lets every view see a write in progress
    mutationFn: send,
    retry: false,
    networkMode: "always",
    onMutate: () => client.cancelQueries({ queryKey: keys.killSwitch }),
    onSettled: async () => {
      await client.cancelQueries({ queryKey: keys.killSwitch });
      void client.resetQueries({ queryKey: keys.killSwitch });
    },
  });
}

/**
 * The server runs the writes in the order they arrive, and two requests can arrive either way round. So an engage
 * clicked during a release is sent at once and again when it ends: this beats a release queued before the second engage.
 */
export function useKillSwitchWrites() {
  // Settles when the release request in flight ends, however it ends.
  const releasing = useRef<Promise<void> | null>(null);

  const engage = useKillSwitchWrite(async (reason: string) => {
    const post = async () => {
      const body = { reason }, signal = AbortSignal.timeout(TIMEOUT_MS); // blank is stored as "unspecified"
      return unwrap(await api.POST("/api/v1/killswitch/engage", { body, signal }));
    };
    const ended = releasing.current;
    if (!ended) return post();
    await Promise.allSettled([post(), ended]);
    return post();
  });

  // The phrase is taken out of its box as it is sent, so the mutation cache does not keep it. `engage_count` is the
  // value the dialog showed: if the switch was engaged again since, the server refuses (409) and nothing is released.
  const release = useKillSwitchWrite((box: { phrase: string; engage_count: string }) => {
    const body = { phrase: box.phrase, engage_count: box.engage_count };
    box.phrase = "";
    const signal = AbortSignal.timeout(TIMEOUT_MS);
    const sent = (async () => unwrap(await api.POST("/api/v1/killswitch/release", { body, signal })))();
    const done = () => {
      releasing.current = null;
    };
    releasing.current = sent.then(done, done);
    return sent;
  });

  return { engage, release };
}
