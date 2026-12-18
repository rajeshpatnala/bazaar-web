import { useEffect, useState } from "react";

const RECHECK_MS = 1_000;

/** Past the bound, or stamped in the future: then the clock was set back and the age is unknowable. */
const isPast = (age: number, maxAgeMs: number) => age >= maxAgeMs || age < -RECHECK_MS;

/**
 * True once the read stamped `readAt` (epoch ms, 0 = never read) is `maxAgeMs` old, even if nothing else re-renders.
 * The age is the clock now minus that stamp, checked on first render, at least every second (sleep and tab throttling
 * delay long timers) and when the tab is shown again. A clock set back makes the age unknowable, so that counts as too
 * old as well, until a newer read arrives.
 */
export function useTooOld(readAt: number, maxAgeMs: number): boolean {
  // A cached read that fails this is never painted as current, not even for the first frame.
  const [oldStamp, setOldStamp] = useState(() =>
    readAt && isPast(Date.now() - readAt, maxAgeMs) ? readAt : 0,
  );
  useEffect(() => {
    if (!readAt) return;
    let seen = Date.now();
    let t: ReturnType<typeof setTimeout> | undefined;
    const check = () => {
      clearTimeout(t);
      const now = Date.now();
      const age = now - readAt;
      // A step back smaller than the read's age leaves the age positive, so the clock is also compared with itself.
      if (isPast(age, maxAgeMs) || now < seen - RECHECK_MS) {
        setOldStamp(readAt);
        return;
      }
      seen = now;
      t = setTimeout(check, Math.min(maxAgeMs - age, RECHECK_MS));
    };
    t = setTimeout(check, 0);
    document.addEventListener("visibilitychange", check);
    return () => {
      clearTimeout(t);
      document.removeEventListener("visibilitychange", check);
    };
  }, [readAt, maxAgeMs]);
  return readAt !== 0 && oldStamp === readAt;
}
