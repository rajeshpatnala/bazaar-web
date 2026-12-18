import { useId, useState, type KeyboardEvent } from "react";
import { Button } from "../../shared/ui/Button";
import { Modal } from "../../shared/ui/Modal";

const MAX_BYTES = 500; // the server's cap, in bytes
const tooLong = (s: string) => new TextEncoder().encode(s).length > MAX_BYTES;
/** A lone half of a character pair is replaced, as the server cannot read a request that holds one. */
const wellFormed = (s: string) => new TextDecoder().decode(new TextEncoder().encode(s));

/**
 * Nothing about the reason may block, delay or add a step to engaging (owner, 2026-11-28): a too-long one is sent blank.
 * The box comes after the buttons, so the first focus and the Tab order do not depend on it. The dialog is anchored at the
 * top, so a warning that appears under the buttons does not move them. Most of the explanation is under the buttons too,
 * so that "Engage now" is on a 320x568 screen when the dialog opens.
 */
export function EngageDialog({
  onCancel,
  onConfirm,
  notCancelled,
  initialReason,
  returnFocus,
}: {
  onCancel: () => void;
  onConfirm: (reason: string) => void;
  notCancelled: string;
  initialReason: string;
  returnFocus: () => HTMLElement | null;
}) {
  const [reason, setReason] = useState(initialReason);
  const id = useId();
  const long = tooLong(reason);
  const warning = long ? `${id}-warning` : undefined;
  const confirm = () => onConfirm(long ? "" : wellFormed(reason));
  /** Enter is "Engage now". An Enter that ends an input method composition (229 in Safari) or repeats is ignored. */
  const onEnter = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key !== "Enter" || e.repeat || e.nativeEvent.isComposing || e.keyCode === 229) return;
    e.preventDefault(); // focus moves back to the opener as the dialog closes, and must not press it
    confirm();
  };
  return (
    <Modal title="Engage the kill switch" onClose={onCancel} anchorTop returnFocus={returnFocus}>
      <p>New entries are blocked; open positions stay open.</p>
      <div className="dialog-actions">
        <Button variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
        <Button className="safety-stop" aria-describedby={warning} onClick={confirm}>
          Engage now
        </Button>
      </div>
      <p>
        This is the emergency stop: new entries are blocked. {notCancelled} It never places an
        order.
      </p>
      <p>Once saved, it stays on after a restart. To turn it off, you type the release phrase.</p>
      <label htmlFor={id} className="safety-reason-label">
        Reason (optional)
      </label>
      <input
        id={id}
        className="safety-input"
        value={reason}
        autoComplete="off"
        spellCheck={false}
        aria-describedby={warning ? `${warning} ${id}-hint` : `${id}-hint`}
        onChange={(e) => setReason(e.target.value)}
        onKeyDown={onEnter}
      />
      <div className="safety-warning-slot safety-warning-reason">
        {long && (
          <p id={warning} role="alert">
            This reason is over {MAX_BYTES} bytes, so it will not be saved: Engage now engages with
            a blank reason. To keep a reason, shorten it first.
          </p>
        )}
      </div>
      <p id={`${id}-hint`} className="lbl">
        To save a reason, type it before you press Engage now; Enter in this box does the same.
        Blank is saved as &quot;unspecified&quot;. If the switch is already saved as on, the first
        reason is kept. The reason is recorded in logs and history, so do not type passwords, keys
        or tokens.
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
        Releasing removes the emergency stop, so new orders can go ahead again. Each order still
        needs the safety checks and your approval.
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
      {/* Both spaces are there from the start, so a warning never moves the buttons. */}
      <div className="safety-warning-slot safety-warning-long">
        {long && <p role="alert">That is too long to be the phrase.</p>}
      </div>
      <div className="safety-warning-slot safety-warning-stale">
        {stale && (
          <p role="alert">
            The kill switch state changed or is no longer confirmed. Close this and check it again.
          </p>
        )}
      </div>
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
