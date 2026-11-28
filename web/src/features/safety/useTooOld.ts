import { useEffect, useState } from "react";

const RECHECK_MS = 1_000;

/**
 * True once the read stamped `readAt` (epoch ms, 0 = never read) is `maxAgeMs` old, even if nothing else re-renders.
 * The clock is read again at least every second, because sleep and tab throttling delay long timers. A clock set back
 * makes the age unknowable, so that counts as too old as well.
 */
export function useTooOld(readAt: number, maxAgeMs: number): boolean {
  const [oldStamp, setOldStamp] = useState(0);
  useEffect(() => {
    if (!readAt) return;
    const check = () => {
      const age = Date.now() - readAt;
      if (age >= maxAgeMs || age < -RECHECK_MS) setOldStamp(readAt);
      else t = setTimeout(check, Math.min(maxAgeMs - age, RECHECK_MS));
    };
    let t = setTimeout(check, 0);
    return () => clearTimeout(t);
  }, [readAt, maxAgeMs]);
  return readAt !== 0 && oldStamp === readAt;
}
