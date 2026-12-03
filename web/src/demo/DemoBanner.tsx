import { activeScenario, SCENARIOS, switchScenario } from "./scenarioChoice";

/** Fixed text beside the disclaimer. No props, no dismiss; the shell shows it only in demo mode. */
export function DemoBanner() {
  const { scenario, unknown } = activeScenario();
  return (
    <div className="demo-banner">
      <p role="note">
        DEMO DATA: invented figures. Not market data and not paper results. Nothing here reaches the
        app&apos;s server.
      </p>
      <label>
        Demo scenario{" "}
        <select defaultValue={scenario} onChange={(e) => switchScenario(e.target.value)}>
          {SCENARIOS.map((s) => (
            <option key={s} value={s}>
              {s}
            </option>
          ))}
        </select>
      </label>
      {unknown && <p>Unknown demo scenario: showing normal</p>}
    </div>
  );
}
