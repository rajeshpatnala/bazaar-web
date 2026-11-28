import { useEffect, useRef } from "react";

/**
 * Ctrl+Shift+K, from anywhere, also while typing or with a dialog open (owner, 2026-11-28). It only opens the engage
 * confirm: it must never engage by itself, and there is no release shortcut.
 */
export function useKillHotkey(open: () => void) {
  const openRef = useRef(open);
  useEffect(() => {
    openRef.current = open;
  });
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (!e.ctrlKey || !e.shiftKey || e.altKey || e.metaKey) return;
      // On a non-Latin keyboard layout the letter is not "k", so the physical position counts there.
      const isK = /^[a-z]$/i.test(e.key) ? e.key.toLowerCase() === "k" : e.code === "KeyK";
      if (!isK) return;
      e.preventDefault(); // some browsers use this chord themselves
      if (!e.repeat) openRef.current();
    };
    // Capture phase: no field or dialog below can swallow it first.
    document.addEventListener("keydown", onKeyDown, true);
    return () => document.removeEventListener("keydown", onKeyDown, true);
  }, []);
}
