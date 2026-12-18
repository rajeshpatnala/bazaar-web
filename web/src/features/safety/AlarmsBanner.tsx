import { useQuery } from "@tanstack/react-query";
import { formatIstIso } from "../../shared/lib/format-ist";
import { alarmsQuery } from "./queries";
import { MAX_READ_AGE_MS } from "./useKillSwitchView";
import { useTooOld } from "./useTooOld";

function since(iso: string): string {
  try {
    return formatIstIso(iso);
  } catch {
    return "time unavailable";
  }
}

/** Server alarms. An unreadable list is said out loud and never shown as "no alarms". */
export function AlarmsBanner() {
  const query = useQuery(alarmsQuery);
  const alarms = query.data ?? [];
  // A hung read changes nothing on screen by itself, so the last good read also expires by age.
  const tooOld = useTooOld(query.dataUpdatedAt, MAX_READ_AGE_MS);
  // With no data, a retry goes back to pending; the error count keeps it "unknown" until a read works.
  const unknown = query.isError || tooOld || (!query.data && query.errorUpdateCount > 0);
  if (query.isPending && !unknown) {
    return (
      <p role="status" className="safety-alarm-checking">
        Checking alarms...
      </p>
    );
  }
  if (!unknown && alarms.length === 0) return null;
  return (
    <div role="alert" className="safety-alarms">
      {unknown && (
        <p>
          <strong>Alarms unknown.</strong> The alarm list cannot be read, so do not assume all is
          well.
          {alarms.length > 0 && " Below is the last list that was read; it may be out of date."}
        </p>
      )}
      {alarms.length > 0 && (
        <>
          <p>
            <strong>
              {alarms.length === 1
                ? "1 alarm needs attention"
                : `${alarms.length} alarms need attention`}
            </strong>
          </p>
          <ul>
            {alarms.map((a, n) => (
              <li key={`${n}-${a.code}`}>
                <bdi>{a.message}</bdi>{" "}
                <span className="safety-alarm-meta">
                  Since {since(a.since)} (<bdi>{a.code}</bdi>)
                </span>
              </li>
            ))}
          </ul>
        </>
      )}
    </div>
  );
}
