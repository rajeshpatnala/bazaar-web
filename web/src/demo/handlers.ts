/**
 * Demo answers: a list of its own, over the invented dataset in `./data` (the mock fixtures stay as they are).
 * The last handlers answer every other `/api` and `/auth` request, so none can leave the browser.
 */
import { http, HttpResponse, type RequestHandler } from "msw";
import type { components } from "../api/schema";
import { authMeFixture, problemFixture, statusFixture } from "../mocks/handlers";
import { demoApprovals, demoApproveAnswer, demoPreview } from "./data/approvals";
import { demoIdeasResponse } from "./data/ideas";
import { demoOverview } from "./data/overview";
import { demoAlarms, demoEngage, demoKillSwitch, demoRelease, type KillAnswer } from "./data/safety";

type S = components["schemas"];

const problem = (body: S["Problem"]) =>
  HttpResponse.json<S["Problem"]>(body, {
    status: body.status,
    headers: { "Content-Type": "application/problem+json" },
  });

const notInDemo = () =>
  problem({
    ...problemFixture(501, "not_in_demo"),
    detail: "This is not part of the demo. Nothing was sent to the app's server.",
  });

const kill = (a: KillAnswer) => (a.status === 200 ? HttpResponse.json(a.body) : problem(a.body));

export const demoHandlers: RequestHandler[] = [
  http.get("/api/v1/auth/me", () => HttpResponse.json<S["AuthMeDto"]>(authMeFixture)),
  // The current time, so that expiry judged from the server time behaves as it does for real.
  http.get("/api/v1/status", () =>
    HttpResponse.json<S["StatusDto"]>({ ...statusFixture, server_time: new Date().toISOString(), alarms: demoAlarms() }),
  ),
  http.get("/api/v1/ideas", () => HttpResponse.json(demoIdeasResponse())),
  http.get("/api/v1/overview", () => HttpResponse.json(demoOverview())),
  http.get("/api/v1/approvals", () => HttpResponse.json<S["ApprovalListDto"]>(demoApprovals())),
  http.post<{ id: string }>("/api/v1/ideas/:id/paper-preview", ({ params }) => {
    const preview = demoPreview(params.id);
    return preview ? HttpResponse.json(preview) : problem(problemFixture(404, "not_found"));
  }),
  // Records nothing, whatever the id, the kill switch or the expiry.
  http.post("/api/v1/approvals/:id/approve", () => HttpResponse.json(demoApproveAnswer)),
  http.get("/api/v1/killswitch", () => HttpResponse.json<S["KillSwitchDto"]>(demoKillSwitch())),
  http.post("/api/v1/killswitch/engage", async ({ request }) => kill(demoEngage(await request.text()))),
  http.post("/api/v1/killswitch/release", async ({ request }) => kill(demoRelease(await request.text()))),
  http.get("/api/v1/alarms", () => HttpResponse.json<S["AlarmDto"][]>(demoAlarms())),
  // Keep last: the first matching handler wins.
  ...["/api", "/api/*", "/auth", "/auth/*"].map((path) => http.all(path, notInDemo)),
];
