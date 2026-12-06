import { useState, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { ApiError } from "../api/client";
import { authMeQuery } from "../api/queries";
import { killSwitchQuery } from "../features/safety/queries";
import { MAX_READ_AGE_MS } from "../features/safety/useKillSwitchView";
import { useTooOld } from "../features/safety/useTooOld";
import { SessionEnded } from "./SessionEnded";

/** Renders children only with a live session; the disclaimer lives outside the gate. */
export function SessionGate({ children }: { children: ReactNode }) {
  const me = useQuery(authMeQuery);
  // A 401 sticks until a probe succeeds: a later error or a pending retry replaces it, and old data stays cached.
  const [ended, setEnded] = useState(false);
  const unauthorised = me.error instanceof ApiError && me.error.status === 401;
  if (unauthorised && !ended) setEnded(true);
  if (me.isSuccess && ended) setEnded(false);
  // Only watches the kill switch panel's poll (never fetches): a read newer than the failure shows the server answers.
  const poll = useQuery({ ...killSwitchQuery, enabled: false });
  const pollTooOld = useTooOld(poll.dataUpdatedAt, MAX_READ_AGE_MS); // a hung poll stops being proof
  const [failedAt, setFailedAt] = useState(0); // when this run of failed probes began
  if (me.isError && !failedAt) setFailedAt(me.errorUpdatedAt);
  if (me.isSuccess && failedAt) setFailedAt(0);
  if (unauthorised || (ended && !me.isSuccess)) return <SessionEnded />;
  // A repeat of a probe that never worked is pending again; it keeps saying "cannot reach" meanwhile.
  if (me.isPending && me.errorUpdateCount === 0) return <p>Checking session...</p>;
  const unreachable = <p role="alert">Cannot reach the Bazaar server. Is the app still running?</p>;
  // Gate on data, not on the latest error: a failed later probe must not remove the kill switch.
  if (!me.data) return unreachable;
  return (
    <>
      {me.isError &&
        !(poll.isSuccess && !pollTooOld && poll.dataUpdatedAt > failedAt) &&
        unreachable}
      {children}
    </>
  );
}
