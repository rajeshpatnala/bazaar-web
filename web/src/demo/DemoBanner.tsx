/** Fixed text beside the disclaimer. No props, no dismiss; the shell shows it only in demo mode. */
export function DemoBanner() {
  return (
    <p role="note" className="demo-banner">
      DEMO DATA: invented figures. Not market data and not paper results. Nothing here reaches the
      app&apos;s server.
    </p>
  );
}
