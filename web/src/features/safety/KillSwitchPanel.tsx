import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { ApiError } from "../../api/client";
import { formatIstClock } from "../../shared/lib/format-ist";
import { Button } from "../../shared/ui/Button";
import { Disclosure } from "../../shared/ui/Disclosure";
import { ErrorView } from "../../shared/ui/StateViews";
import { Tag } from "../../shared/ui/Tag";
import { EngageDialog, ReleaseDialog } from "./KillSwitchDialogs";
import { useKillSwitchWrites } from "./queries";
import { useKillHotkey } from "./useKillHotkey";
import { useKillSwitchView, type State } from "./useKillSwitchView";

const NOT_CANCELLED =
  "Orders already accepted are not cancelled and open positions are not closed.";

const TEXT: Record<State, string> = {
  checking: "Checking the kill switch. Do not assume it is off.",
  sending: "Sending your request. The state is not confirmed yet.",
  unknown:
    "Cannot confirm the state. Do not assume new orders are blocked; engage the switch if you want them blocked.",
  unreadable: "The server cannot read the saved state, so it treats the switch as engaged.",
  engaged: `New entries are blocked. ${NOT_CANCELLED}`,
  off: "The kill switch is not blocking orders. Other safety checks still apply.",
};

/** Only a problem+json refusal is definite. Silence, a timeout (408) or a server fault may follow a saved write. */
function failureText(e: unknown, action: "Engage" | "Release"): string {
  if (
    e instanceof ApiError &&
    e.status > 0 &&
    e.status !== 408 &&
    !["unknown", "internal"].includes(e.code)
  ) {
    return `${action} failed. ${e.message}`;
  }
  return action === "Engage"
    ? "Engage: no clear answer from the server, so the result is unknown. Engage again unless the state above shows ENGAGED."
    : "Release: no clear answer from the server, so the result is unknown. Check the state above.";
}

/** Takes focus as it appears, so the page scrolls to it from the pinned bar. An open dialog keeps focus. */
function Failure({ children }: { children: ReactNode }) {
  const box = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (!document.querySelector('[role="dialog"]')) box.current!.focus();
  }, []);
  return (
    <div ref={box} tabIndex={-1}>
      {children}
    </div>
  );
}

export function KillSwitchPanel() {
  const { engage, release } = useKillSwitchWrites();
  // Two states, so the engage confirm can open above the release dialog without closing it.
  const [engaging, setEngaging] = useState(false);
  const bar = useRef<HTMLDivElement>(null);
  // Where focus goes when the confirm closes with no dialog under it, however it was opened (some browsers do not focus
  // a clicked button). A disabled button cannot take focus, and neither can the box-less section: then the bar does.
  const stopButton = () =>
    bar.current?.querySelector<HTMLElement>(".safety-stop:enabled") ?? bar.current;
  // Open when not null; it keeps the reason and engage count read when the dialog opened.
  const [releasing, setReleasing] = useState<null | { reason: string | null; count: string }>(null);
  const { query, state, badge, readAt } = useKillSwitchView();
  const reason = state === "engaged" ? (query.data?.reason ?? null) : null;
  const count = state === "engaged" ? (query.data?.engage_count ?? "") : "";
  // Like the button, the hotkey waits while an engage is being sent. The confirm opens above any other dialog.
  useKillHotkey(() => {
    if (!engage.isPending) setEngaging(true);
  });
  // The reason last sent: offered again only while that engage shows as failed. Cancel forgets it.
  const [lastReason, setLastReason] = useState("");

  return (
    // The section has no box of its own (CSS), so the bar stays pinned while the whole page scrolls.
    <section className="safety-panel" aria-label="Kill switch">
      <div ref={bar} tabIndex={-1} className={`safety-bar safety-${state}`}>
        <div className="safety-bar-state">
          <p aria-live="polite">
            <strong>Kill switch</strong> <Tag tone={badge.tone}>{badge.tag}</Tag>
          </p>
          {/* Outside the live region: a new time on every poll is not announced. */}
          {readAt > 0 && <span className="safety-read-at">read {formatIstClock(readAt)}</span>}
        </div>
        {/* Offered in every state: engaging is the safe direction and safe to repeat. */}
        <Button
          className="safety-stop"
          disabled={engage.isPending}
          aria-keyshortcuts="Control+Shift+K"
          title="Shortcut: Ctrl+Shift+K (asks you to confirm)"
          onClick={() => setEngaging(true)}
        >
          Engage kill switch
        </Button>
      </div>
      <div className={`safety-details safety-${state}`}>
        <div className="safety-row">
          <p className="safety-status" aria-live="polite">
            {TEXT[state]}
          </p>
          {state === "engaged" && (
            <Button variant="ghost" onClick={() => setReleasing({ reason, count })}>
              Release...
            </Button>
          )}
        </div>
        {reason && (
          <p className="safety-reason">
            Reason: <bdi>{reason}</bdi>
          </p>
        )}
        {query.error instanceof ApiError && query.error.status === 401 && (
          <Failure>
            <p>Your session has ended. Open Bazaar again from its login link.</p>
          </Failure>
        )}
        {engage.isError && (
          <Failure>
            <ErrorView message={failureText(engage.error, "Engage")} />
          </Failure>
        )}
        {release.isError && (
          <Failure>
            <ErrorView message={failureText(release.error, "Release")} />
          </Failure>
        )}
        <Disclosure summary="Why is there a kill switch?">
          It is your emergency stop. Use it if prices, orders or the app look wrong. It blocks new
          entries. {NOT_CANCELLED} Once saved, the real switch stays on after a restart (the demo
          switch resets when you reload), and you turn it off by typing the release phrase.
          Shortcut: Ctrl+Shift+K opens the confirmation to engage; it never engages by itself.
        </Disclosure>
      </div>
      {engaging && (
        <EngageDialog
          notCancelled={NOT_CANCELLED}
          initialReason={engage.isError ? lastReason : ""}
          returnFocus={stopButton}
          onCancel={() => {
            setLastReason("");
            setEngaging(false);
          }}
          onConfirm={(text) => {
            setEngaging(false);
            setLastReason(text);
            // A write still in flight keeps its place: the state stays unconfirmed until it settles.
            if (!release.isPending) release.reset();
            engage.mutate(text);
          }}
        />
      )}
      {releasing && (
        <ReleaseDialog
          reason={releasing.reason}
          confirmable={
            state === "engaged" && reason === releasing.reason && count === releasing.count
          }
          onCancel={() => setReleasing(null)}
          onConfirm={(phrase) => {
            setReleasing(null);
            if (!engage.isPending) engage.reset();
            release.mutate({ phrase, engage_count: releasing.count });
          }}
        />
      )}
    </section>
  );
}
