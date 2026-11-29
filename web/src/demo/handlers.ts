/**
 * Demo answers: a list of its own, built from the mock fixtures (which stay as they are). All figures are invented.
 * The last handlers answer every other `/api` and `/auth` request, so none can leave the browser.
 */
import { http, HttpResponse, type RequestHandler } from "msw";
import type { components } from "../api/schema";
import type { ApprovalResult } from "../features/orders/types";
import { accountHandlers } from "../mocks/account";
import { authMeFixture, problemFixture, statusFixture } from "../mocks/handlers";
import { ideasHandlers } from "../mocks/ideas";
import { ordersHandlers } from "../mocks/orders";
import { safetyHandlers } from "../mocks/safety";

type S = components["schemas"];

const notInDemo = () =>
  HttpResponse.json<S["Problem"]>(
    {
      ...problemFixture(501, "not_in_demo"),
      detail: "This is not part of the demo. Nothing was sent to the app's server.",
    },
    { status: 501, headers: { "Content-Type": "application/problem+json" } },
  );

export const demoHandlers: RequestHandler[] = [
  http.get("/api/v1/auth/me", () => HttpResponse.json<S["AuthMeDto"]>(authMeFixture)),
  // The current time, so that expiry judged from the server time behaves as it does for real.
  http.get("/api/v1/status", () =>
    HttpResponse.json<S["StatusDto"]>({ ...statusFixture, server_time: new Date().toISOString() }),
  ),
  ...ideasHandlers,
  // Ahead of the mock one, which claims a recorded order. The demo records nothing, in any state.
  http.post("/api/v1/approvals/:id/approve", () =>
    HttpResponse.json<ApprovalResult>({ status: "rejected", message: "Demo only: nothing was sent or recorded." }),
  ),
  ...ordersHandlers,
  ...accountHandlers,
  ...safetyHandlers,
  // Keep last: the first matching handler wins.
  ...["/api", "/api/*", "/auth", "/auth/*"].map((path) => http.all(path, notInDemo)),
];
