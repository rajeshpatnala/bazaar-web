import { useEffect, useId, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { demoEnabled } from "../../demo/enabled";
import { Tag } from "./Tag";

const FOCUSABLE =
  'a[href],button:not([disabled]),input:not([disabled]),select,textarea,[tabindex]:not([tabindex="-1"])';

/** Open dialogs, oldest first. Only the last one, which is drawn on top, handles keys. */
const stack: HTMLElement[] = [];

/** Accessible dialog: labelled, Esc closes, Tab is trapped, focus returns to the opener. */
export function Modal({
  title,
  onClose,
  anchorTop,
  returnFocus,
  children,
}: {
  title: string;
  onClose: () => void;
  /** Keeps the top edge still, so content added lower down does not move what is above it. */
  anchorTop?: boolean;
  /**
   * When set, closing never gives focus back to the opener, which may be an action button such as Approve: the next Enter
   * would press it. Focus goes to the dialog underneath (the box itself), or with none open to the element returned here.
   */
  returnFocus?: (() => HTMLElement | null) | undefined;
  children: ReactNode;
}) {
  const titleId = useId();
  const ref = useRef<HTMLDivElement>(null);
  const closeRef = useRef(onClose);
  const returnRef = useRef(returnFocus);
  useEffect(() => {
    closeRef.current = onClose;
    returnRef.current = returnFocus;
  });

  useEffect(() => {
    const opener = document.activeElement as HTMLElement | null;
    const node = ref.current!;
    stack.push(node);
    (node.querySelector<HTMLElement>(FOCUSABLE) ?? node).focus();
    node.scrollTop = 0; // focusing may have scrolled the title out of view; on open only
    const onKeyDown = (e: KeyboardEvent) => {
      if (stack[stack.length - 1] !== node) return;
      if (e.key === "Escape") {
        e.preventDefault();
        closeRef.current();
        return;
      }
      if (e.key !== "Tab") return;
      const items = [...node.querySelectorAll<HTMLElement>(FOCUSABLE)];
      if (items.length === 0) {
        e.preventDefault();
        return;
      }
      const first = items[0]!;
      const last = items[items.length - 1]!;
      const active = document.activeElement;
      // From the box itself, Shift+Tab would otherwise leave the dialog.
      if (e.shiftKey && (active === first || active === node || !node.contains(active))) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && (active === last || !node.contains(active))) {
        e.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      const wasTop = stack[stack.length - 1] === node;
      const at = stack.indexOf(node);
      if (at >= 0) stack.splice(at, 1); // -1 would remove another dialog's entry
      if (!wasTop) return; // a dialog closing underneath must not take focus from the one on top
      const below = stack[stack.length - 1];
      if (returnRef.current) {
        // Both are always on screen (a dialog, or the pinned bar), so the page must not move.
        (below ?? returnRef.current())?.focus({ preventScroll: true });
        return;
      }
      opener?.focus?.();
      // The opener may be gone or disabled by now; focus then stays in the dialog that is left.
      if (below && !below.contains(document.activeElement)) below.focus();
    };
  }, []);

  // In the body, so the last opened is drawn on top, wherever it was opened from (a pinned bar would trap it).
  return createPortal(
    <div className={anchorTop ? "ui-backdrop ui-backdrop-top" : "ui-backdrop"}>
      <div
        ref={ref}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        className="ui-modal"
      >
        {demoEnabled(import.meta.env) && <Tag tone="warn">DEMO</Tag>}
        <h2 id={titleId}>{title}</h2>
        {children}
      </div>
    </div>,
    document.body,
  );
}
