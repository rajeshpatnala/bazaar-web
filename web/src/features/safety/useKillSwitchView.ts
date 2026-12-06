import { useIsMutating, useQuery } from "@tanstack/react-query";
import { keys } from "../../api/keys";
import type { TagTone } from "../../shared/ui/Tag";
import { killSwitchQuery, POLL_MS, TIMEOUT_MS, type KillSwitch } from "./queries";
import { useTooOld } from "./useTooOld";

/** One poll interval plus one read's time limit: past this age the last read no longer counts as current. */
export const MAX_READ_AGE_MS = POLL_MS + TIMEOUT_MS;

export type State = "checking" | "sending" | "unknown" | "unreadable" | "engaged" | "off";

/** The one state-to-tag map, so no two places can label a state differently. */
const BADGE: Record<State, { tag: string; tone: TagTone }> = {
  checking: { tag: "UNKNOWN", tone: "warn" },
  sending: { tag: "UNKNOWN", tone: "warn" },
  unknown: { tag: "UNKNOWN", tone: "warn" },
  unreadable: { tag: "UNKNOWN", tone: "warn" },
  engaged: { tag: "ENGAGED", tone: "sell" },
  off: { tag: "OFF", tone: "neutral" },
};

/** "off" needs every flag to agree; any doubt reads as engaged or unknown. */
function stateOf(d: KillSwitch): State {
  if (!d.readable) return "unreadable";
  return d.engaged || d.latched ? "engaged" : "off";
}

/** What may be shown about the kill switch now. Every place that shows it takes it from here. */
export function useKillSwitchView() {
  // Any engage or release in flight, whoever sent it.
  const sending = useIsMutating({ mutationKey: keys.killSwitch }) > 0;
  const query = useQuery(killSwitchQuery);
  const tooOld = useTooOld(query.dataUpdatedAt, MAX_READ_AGE_MS);
  // A write in progress, then a failed read, win over cached data: old state is never shown as current.
  let state: State = "checking";
  if (sending) state = "sending";
  // With no data, a retry goes back to pending; the error count keeps it "unknown" until a read works or the cache is reset.
  else if (query.isError || tooOld || (!query.data && query.errorUpdateCount > 0))
    state = "unknown";
  else if (query.data) state = stateOf(query.data);
  // OFF and ENGAGED always say when they were read, so an old one cannot pass for current.
  const readAt = state === "off" || state === "engaged" ? query.dataUpdatedAt : 0;
  return { query, state, badge: BADGE[state], readAt };
}
