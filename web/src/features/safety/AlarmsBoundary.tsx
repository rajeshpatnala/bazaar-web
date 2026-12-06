import { Component, type ReactNode } from "react";

/** A crash in the alarms banner stays here: it must never take the kill switch or the disclaimer with it. */
export class AlarmsBoundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  override state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  override render() {
    if (!this.state.failed) return this.props.children;
    return (
      <div role="alert" className="safety-alarms">
        <p>
          <strong>Alarms unknown.</strong> The alarm list cannot be shown, so do not assume all is
          well.
        </p>
      </div>
    );
  }
}
