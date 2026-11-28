import { useId, useState } from "react";
import { Button } from "../../shared/ui/Button";
import { Modal } from "../../shared/ui/Modal";

const MAX_BYTES = 500; // the server's cap, in bytes
const tooLong = (s: string) => new TextEncoder().encode(s).length > MAX_BYTES;
/** A lone half of a character pair is replaced, as the server cannot read a request that holds one. */
const wellFormed = (s: string) => new TextDecoder().decode(new TextEncoder().encode(s));

/**
 * Nothing about the reason may block, delay or add a step to engaging (owner, 2026-11-28): a too-long one is sent blank.
 * The box comes after the buttons, so the first focus, the Tab order and the place of "Engage now" do not depend on it.
 */
export function EngageDialog({
  onCancel,
  onConfirm,
  notCancelled,
}: {
  onCancel: () => void;
  onConfirm: (reason: string) => void;
  notCancelled: string;
}) {
  const [reason, setReason] = useState("");
  const id = useId();
  const long = tooLong(reason);
  return (
    <Modal title="Engage the kill switch" onClose={onCancel}>
      <p>This is the emergency stop: new entries are blocked. {notCancelled} It never places an order.</p>
      <p>Once saved, it stays on after a restart. To turn it off, you type the release phrase.</p>
      <div className="dialog-actions">
        <Button variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
        <Button className="safety-stop" onClick={() => onConfirm(long ? "" : wellFormed(reason))}>
          Engage now
        </Button>
      </div>
      <label htmlFor={id} className="safety-reason-label">
        Reason (optional)
      </label>
      {long && (
        <p role="alert">
          This reason is over {MAX_BYTES} bytes, so it will not be saved: Engage now engages with a blank reason. To keep
          a reason, shorten it first.
        </p>
      )}
      <input
        id={id}
        className="safety-input"
        value={reason}
        autoComplete="off"
        aria-describedby={`${id}-hint`}
        onChange={(e) => setReason(e.target.value)}
      />
      <p id={`${id}-hint`} className="lbl">
        To save a reason, type it before you press Engage now. Blank is saved as &quot;unspecified&quot;. If the switch is
        already saved as on, the first reason is kept.
      </p>
    </Modal>
  );
}

/** The phrase is sent exactly as typed; only the server decides whether it matches. */
export function ReleaseDialog({
  onCancel,
  onConfirm,
  reason,
  confirmable,
}: {
  onCancel: () => void;
  onConfirm: (phrase: string) => void;
  reason: string | null;
  confirmable: boolean;
}) {
  const [phrase, setPhrase] = useState("");
  const id = useId();
  const long = tooLong(phrase);
  const [stale, setStale] = useState(false); // latched: once unconfirmable, only a newly opened dialog can confirm
  if (!confirmable && !stale) setStale(true);
  return (
    <Modal title="Release the kill switch" onClose={onCancel}>
      <p>
        Releasing removes the emergency stop, so new orders can go ahead again. Each order still needs the safety checks
        and your approval.
      </p>
      {reason ? (
        <p className="safety-reason">
          It was engaged for: <bdi>{reason}</bdi>
        </p>
      ) : (
        <p className="safety-reason">
          No saved reason: the last engage may not have been saved. Find out why before you release.
        </p>
      )}
      <label htmlFor={id}>Release phrase</label>
      <input
        id={id}
        className="safety-input"
        value={phrase}
        autoComplete="off"
        autoCapitalize="off"
        spellCheck={false}
        aria-describedby={`${id}-hint`}
        onChange={(e) => setPhrase(e.target.value)}
      />
      <p id={`${id}-hint`} className="lbl">
        Type it exactly as set in config/risk.toml (kill_switch_release_phrase).
      </p>
      {long && <p role="alert">That is too long to be the phrase.</p>}
      {stale && (
        <p role="alert">The kill switch state changed or is no longer confirmed. Close this and check it again.</p>
      )}
      <div className="dialog-actions">
        <Button variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
        <Button disabled={stale || long || phrase.trim() === ""} onClick={() => onConfirm(phrase)}>
          Confirm release
        </Button>
      </div>
    </Modal>
  );
}
