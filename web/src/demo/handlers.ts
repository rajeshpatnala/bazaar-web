/**
 * Demo answers: a list of its own, built from the mock fixtures (which stay as they are). Ideas, the paper preview,
 * approve, the kill switch and the alarm answer from demo code. All figures are invented.
 * The last handlers answer every other `/api` and `/auth` request, so none can leave the browser.
 */
import { http, HttpResponse, type RequestHandler } from "msw";
import type { components } from "../api/schema";
import type { IdeasResponse } from "../features/ideas/types";
import type { ApprovalResult } from "../features/orders/types";
import type { Overview } from "../features/overview/types";
import { authMeFixture, problemFixture, statusFixture } from "../mocks/handlers";
import { demoApprovals, demoPreview } from "./samples/approvals";
import { demoIdeaList, demoIdeas } from "./samples/ideas";
import { demoOverview } from "./samples/overview";
import {
  demoAlarms,
  demoEngage,
  demoKillSwitch,
  demoRelease,
  type KillAnswer,
} from "./samples/safety";

// The scenario bodies reach `scenario.ts` through here: the samples have one importer (AC-452).
export { demoIdeasLogin, demoIdeasNoScan } from "./samples/ideas";
export { demoOverviewLogin } from "./samples/overview";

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

/** Fits the dialog's "Not approved. " prefix. The same in every state: the demo records nothing. */
const demoApproveAnswer: ApprovalResult = {
  status: "rejected",
  message: "Demo only: nothing was sent or recorded.",
};

const kill = (a: KillAnswer) => (a.status === 200 ? HttpResponse.json(a.body) : problem(a.body));

/** An unknown id gets no figures at all, and is not echoed back. */
const preview = (ideaId: string) => {
  const body = demoPreview(ideaId);
  if (body) return HttpResponse.json(body);
  const blocked = demoIdeaList.some((i) => i.id === ideaId && i.blocked);
  return problem({
    ...problemFixture(404, "not_found"),
    detail: blocked
      ? "This demo idea is blocked, so there is nothing to review."
      : "There is no such demo idea.",
  });
};

export const demoHandlers: RequestHandler[] = [
  http.get("/api/v1/auth/me", () => HttpResponse.json<S["AuthMeDto"]>(authMeFixture)),
  // The current time, so that expiry judged from the server time behaves as it does for real.
  http.get("/api/v1/status", () =>
    HttpResponse.json<S["StatusDto"]>({
      ...statusFixture,
      server_time: new Date().toISOString(),
      alarms: demoAlarms(),
    }),
  ),
  // No shared mock handler is used: the shared approve answer claims a record, and demo figures live in `samples/`.
  http.get("/api/v1/overview", () => HttpResponse.json<Overview>(demoOverview())),
  http.get("/api/v1/ideas", () => HttpResponse.json<IdeasResponse>(demoIdeas())),
  http.post("/api/v1/ideas/:id/paper-preview", ({ params }) => preview(String(params.id))),
  http.post("/api/v1/approvals/:id/approve", () =>
    HttpResponse.json<ApprovalResult>(demoApproveAnswer),
  ),
  http.get("/api/v1/approvals", () => HttpResponse.json<S["ApprovalListDto"]>(demoApprovals())),
  http.get("/api/v1/killswitch", () => HttpResponse.json<S["KillSwitchDto"]>(demoKillSwitch())),
  http.post("/api/v1/killswitch/engage", async ({ request }) =>
    kill(demoEngage(await request.text())),
  ),
  http.post("/api/v1/killswitch/release", async ({ request }) =>
    kill(demoRelease(await request.text())),
  ),
  http.get("/api/v1/alarms", () => HttpResponse.json<S["AlarmDto"][]>(demoAlarms())),
  // Keep last: the first matching handler wins.
  ...["/api", "/api/*", "/auth", "/auth/*"].map((path) => http.all(path, notInDemo)),
];
