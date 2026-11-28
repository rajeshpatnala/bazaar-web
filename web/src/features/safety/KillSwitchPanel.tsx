import { useRef, useState } from "react";
import { ApiError } from "../../api/client";
import { formatIstClock } from "../../shared/lib/format-ist";
import { Button } from "../../shared/ui/Button";
import { Disclosure } from "../../shared/ui/Disclosure";
import { ErrorView } from "../../shared/ui/StateViews";
import { Tag, type TagTone } from "../../shared/ui/Tag";
import { EngageDialog, ReleaseDialog } from "./KillSwitchDialogs";
import { useKillSwitchWrites } from "./queries";
import { useKillHotkey } from "./useKillHotkey";
import { useKillSwitchView, type State } from "./useKillSwitchView";

const NOT_CANCELLED = "Orders already accepted are not cancelled and open positions are not closed.";

const VIEW: Record<State, { tag: string; tone: TagTone; text: string }> = {
  checking: { tag: "UNKNOWN", tone: "warn", text: "Checking the kill switch. Do not assume it is off." },
  sending: { tag: "UNKNOWN", tone: "warn", text: "Sending your request. The state is not confirmed yet." },
  unknown: {
    tag: "UNKNOWN",
    tone: "warn",
    text: "Cannot confirm the state. Do not assume new orders are blocked; engage the switch if you want them blocked.",
  },
  unreadable: {
    tag: "UNKNOWN",
    tone: "warn",
    text: "The server cannot read the saved state, so it treats the switch as engaged.",
  },
  engaged: { tag: "ENGAGED", tone: "sell", text: `New entries are blocked. ${NOT_CANCELLED}` },
  off: { tag: "OFF", tone: "neutral", text: "The kill switch is not blocking orders. Other safety checks still apply." },
};

/** Only a problem+json refusal is definite. Silence, a timeout (408) or a server fault may follow a saved write. */
function failureText(e: unknown, action: "Engage" | "Release"): string {
  if (e instanceof ApiError && e.status > 0 && e.status !== 408 && !["unknown", "internal"].includes(e.code)) {
    return `${action} failed. ${e.message}`;
  }
  return action === "Engage"
    ? "Engage: no clear answer from the server, so the result is unknown. Engage again unless the state above shows ENGAGED."
    : "Release: no clear answer from the server, so the result is unknown. Check the state above.";
}

export function KillSwitchPanel() {
  const { engage, release } = useKillSwitchWrites();
  // Two states, so the engage confirm can open above the release dialog without closing it.
  // How the confirm was opened: it decides where focus goes when it closes.
  const [engaging, setEngaging] = useState<null | "button" | "hotkey">(null);
  const section = useRef<HTMLElement>(null);
  // A disabled button (an engage is being sent) cannot take focus; the panel itself then does.
  const stopButton = () => section.current?.querySelector<HTMLElement>(".safety-stop:enabled") ?? section.current;
  // Open when not null; it keeps the reason that was on screen when the dialog opened.
  const [releasing, setReleasing] = useState<null | { reason: string | null }>(null);
  const { query, state, readAt } = useKillSwitchView(engage.isPending || release.isPending);
  const view = VIEW[state];
  const reason = state === "engaged" ? (query.data?.reason ?? null) : null;
  // Like the button, the hotkey waits while an engage is being sent. The confirm opens above any other dialog.
  useKillHotkey(() => {
    if (!engage.isPending) setEngaging((open) => open ?? "hotkey");
  });
  // The reason last sent: offered again only while that engage shows as failed. Cancel forgets it.
  const [lastReason, setLastReason] = useState("");

  return (
    <section ref={section} tabIndex={-1} className={`safety-panel safety-${state}`} aria-label="Kill switch">
      <div className="safety-row">
        <p className="safety-status" aria-live="polite">
          <strong>Kill switch</strong> <Tag tone={view.tone}>{view.tag}</Tag> {view.text}
        </p>
        <div className="safety-actions">
          {state === "engaged" && (
            <Button variant="ghost" onClick={() => setReleasing({ reason })}>
              Release...
            </Button>
          )}
          {/* Offered in every state: engaging is the safe direction and safe to repeat. */}
          <Button
            className="safety-stop"
            disabled={engage.isPending}
            aria-keyshortcuts="Control+Shift+K"
            title="Shortcut: Ctrl+Shift+K (asks you to confirm)"
            onClick={() => setEngaging("button")}
          >
            Engage kill switch
          </Button>
        </div>
      </div>
      {/* Outside the live region: a new time on every poll is not announced. */}
      {readAt > 0 && <p className="safety-read-at">read {formatIstClock(readAt)}</p>}
      {reason && (
        <p className="safety-reason">
          Reason: <bdi>{reason}</bdi>
        </p>
      )}
      {query.error instanceof ApiError && query.error.status === 401 && <p>Your session has ended. Open Bazaar again from its login link.</p>}
      {engage.isError && <ErrorView message={failureText(engage.error, "Engage")} />}
      {release.isError && <ErrorView message={failureText(release.error, "Release")} />}
      <Disclosure summary="Why is there a kill switch?">
        It is your emergency stop. Use it if prices, orders or the app look wrong. It blocks new entries. {NOT_CANCELLED} Once saved,
        it stays on after a restart, and you turn it off by typing the release phrase. Shortcut: Ctrl+Shift+K opens the
        confirmation to engage; it never engages by itself.
      </Disclosure>
      {engaging && (
        <EngageDialog
          notCancelled={NOT_CANCELLED}
          initialReason={engage.isError ? lastReason : ""}
          returnFocus={engaging === "hotkey" ? stopButton : undefined}
          onCancel={() => {
            setLastReason("");
            setEngaging(null);
          }}
          onConfirm={(text) => {
            setEngaging(null);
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
          confirmable={state === "engaged" && reason === releasing.reason}
          onCancel={() => setReleasing(null)}
          onConfirm={(phrase) => {
            setReleasing(null);
            if (!engage.isPending) engage.reset();
            release.mutate({ phrase });
          }}
        />
      )}
    </section>
  );
}
