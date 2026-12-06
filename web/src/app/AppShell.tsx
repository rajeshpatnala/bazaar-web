import { NavLink, Outlet } from "react-router";
import { DemoBanner } from "../demo/DemoBanner";
import { demoEnabled } from "../demo/enabled";
import { SafetyBar } from "../features/safety/SafetyBar";
import { Disclaimer } from "../shared/ui/Disclaimer";
import { ModeBadge } from "./ModeBadge";
import { SessionGate } from "./SessionGate";

/** The disclaimer is a sibling of the outlet, outside every route and boundary. */
export function AppShell() {
  const demo = demoEnabled(import.meta.env);
  return (
    <div className="shell">
      <header className="shell-header">
        <h1>Bazaar</h1>
        <nav aria-label="Main" className="shell-nav">
          <NavLink to="/" end>
            Home
          </NavLink>
          <NavLink to="/ideas">Ideas</NavLink>
        </nav>
        <ModeBadge />
      </header>
      <main className="shell-main">
        <SessionGate>
          <SafetyBar />
          {/* Wide content scrolls here, not on main: a scrolling main would stop the stop bar from pinning. */}
          <div className="shell-page">
            <Outlet />
          </div>
        </SessionGate>
      </main>
      {/* In demo, one pinned block keeps the banner on screen beside the disclaimer. The disclaimer has no condition. */}
      <div className={demo ? "demo-foot" : undefined}>
        {demo && <DemoBanner />}
        <Disclaimer />
      </div>
    </div>
  );
}
