// Acceptance tests for BZ-LIVE slice 45c: the scenario parser and what each scenario does to answers (AC-454, 465).
import { http, HttpResponse, type RequestHandler } from "msw";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { server } from "../mocks/server";
import { demoHandlers } from "./handlers";
import { applyScenario, parseScenario } from "./scenario";
import { DELAYED } from "./test/demo";

const SCENARIOS = ["normal", "slow", "fail", "stale", "expire", "login", "unavailable"] as const;
type Scenario = (typeof SCENARIOS)[number];
const MIN20 = 20 * 60_000;

vi.setConfig({ testTimeout: 20_000 });

const use = (s: Scenario, handlers: RequestHandler[] = demoHandlers) =>
  server.resetHandlers(...applyScenario(s, handlers));
const call = (method: string, path: string, body = "{}") =>
  fetch(new URL(path, location.origin), {
    method,
    ...(method === "POST" ? { body, headers: { "Content-Type": "application/json" } } : {}),
  });
const json = async (method: string, path: string) => (await call(method, path)).json();

/** Every value of `key` at any depth. */
function values(v: unknown, key: string): unknown[] {
  if (Array.isArray(v)) return v.flatMap((x) => values(x, key));
  if (typeof v !== "object" || v === null) return [];
  return Object.entries(v).flatMap(([k, x]) => (k === key ? [x] : values(x, key)));
}
/** The body without the fields a scenario may rewrite. */
const strip = (v: unknown, keys: string[]): unknown =>
  JSON.parse(JSON.stringify(v, (k, x) => (keys.includes(k) ? undefined : x)));

function expectNear(iso: unknown, from: number, to: number, offset: number) {
  const t = Date.parse(String(iso));
  expect(t, String(iso)).toBeGreaterThanOrEqual(from + offset - 1_500);
  expect(t, String(iso)).toBeLessThanOrEqual(to + offset + 1_500);
}

const READS: [string, string][] = [
  ["GET", "/api/v1/overview"],
  ["GET", "/api/v1/ideas"],
  ["POST", "/api/v1/ideas/demo-reliance/paper-preview"],
];

/** Stands in for bodies that 45b, 45d and 45e add later: nested, listed, path params. */
const later = () => ({
  approvals: {
    approvals: [
      {
        id: "a1",
        symbol: "INFY",
        side: "buy",
        qty: 3,
        created_at: "2031-01-01T10:00:00+05:30",
        expires_at: "2031-01-01T10:05:00+05:30",
      },
      {
        id: "a2",
        symbol: "MARUTI",
        side: "sell",
        qty: 1,
        created_at: "2031-01-01T10:00:00+05:30",
        expires_at: "2031-01-01T10:00:20+05:30",
      },
    ],
  },
  nested: {
    as_of: "2031-01-01T10:00:00+05:30",
    data_delayed: false,
    rows: [
      {
        as_of: "2031-01-01T09:00:00+05:30",
        data_delayed: false,
        price: "10.00",
        since: "2031-01-01T08:00:00+05:30",
      },
    ],
    server_time: "2031-01-01T10:00:00+05:30",
  },
});
function laterHandlers(src = later()): RequestHandler[] {
  return [
    http.get("/api/v1/approvals", () => HttpResponse.json(src.approvals)),
    http.get("/api/v1/later/:id", ({ params }) =>
      HttpResponse.json({ ...src.nested, id: params.id }),
    ),
    http.get("/api/v1/gone", () =>
      HttpResponse.json({ status: 404, code: "not_found" }, { status: 404 }),
    ),
    ...demoHandlers,
  ];
}

describe("slice 45c parseScenario", () => {
  it.each(SCENARIOS)("ac465 demo_scenario_parse_is_exact: ?demo=%s", (s) => {
    expect(parseScenario(`?demo=${s}`)).toEqual({ scenario: s, unknown: false });
    expect(parseScenario(`?x=1&demo=${s}&y=2`)).toEqual({ scenario: s, unknown: false });
  });

  it.each(["", "?", "?x=1", "?demos=fail", "?DEMO=fail"])(
    "ac465 demo_scenario_parse_is_exact: no switch %j is plain normal",
    (q) => {
      expect(parseScenario(q)).toEqual({ scenario: "normal", unknown: false });
    },
  );

  it.each([
    "?demo=",
    "?demo",
    "?demo=FAIL",
    "?demo=Slow",
    "?demo=fail%20",
    "?demo=+fail",
    "?demo=fails",
    "?demo=fai",
    "?demo=fail,slow",
    "?demo=toString",
    "?demo=__proto__",
    "?demo=<script>x</script>",
    "?demo=fail&demo=fail",
    "?demo=fail&demo=slow",
    "?demo=normal&demo=",
  ])("ac454 ac465 demo_unknown_scenario_is_normal: %s", (q) => {
    // Exactly these two fields: the raw value is not carried along.
    expect(parseScenario(q)).toStrictEqual({ scenario: "normal", unknown: true });
  });
});

describe("slice 45c scenarios", () => {
  beforeEach(() => server.resetHandlers(...demoHandlers));
  afterEach(() => {
    server.events.removeAllListeners();
    vi.useRealTimers();
  });

  it("ac454 demo_scenarios_shape_responses: normal changes nothing and adds no delay", async () => {
    use("normal", laterHandlers());
    const t = Date.now();
    expect(await json("GET", "/api/v1/approvals")).toEqual(later().approvals);
    expect(await json("GET", "/api/v1/later/z")).toEqual({ ...later().nested, id: "z" });
    expect(Date.now() - t).toBeLessThan(2_000);
  });

  it("ac454 demo_scenarios_shape_responses: slow delays each response by a fixed 3 s, body unchanged", async () => {
    use("slow", laterHandlers());
    const timed = async (path: string) => {
      const t = performance.now();
      const res = await call("GET", path);
      return { ms: performance.now() - t, status: res.status, body: await res.json() };
    };
    const first = await Promise.all(
      ["/api/v1/approvals", "/api/v1/auth/me", "/api/v1/gone"].map(timed),
    );
    const again = await timed("/api/v1/approvals"); // each response, not only the first
    for (const r of [...first, again]) {
      expect(r.ms).toBeGreaterThanOrEqual(2_900);
    }
    expect(first.map((r) => r.status)).toEqual([200, 200, 404]);
    expect(again.body).toEqual(later().approvals);
  });

  it("ac454 demo_scenarios_shape_responses: fail answers a 503 Problem", async () => {
    use("fail");
    for (const [method, path] of READS) {
      const res = await call(method, path);
      expect(res.status, path).toBe(503);
      expect(res.headers.get("content-type"), path).toContain("application/problem+json");
      expect(await res.json(), path).toMatchObject({ status: 503, code: "demo_unavailable" });
    }
  });

  it("ac454 demo_scenarios_shape_responses: stale makes every as_of 20 minutes old and data delayed", async () => {
    for (const [method, path] of READS) {
      use("normal");
      const plain = await json(method, path);
      use("stale");
      const from = Date.now();
      const body = await json(method, path);
      const to = Date.now();
      expect(values(body, "as_of").length, path).toBeGreaterThan(0);
      for (const v of values(body, "as_of")) expectNear(v, from, to, -MIN20);
      for (const v of values(body, "data_delayed")) expect(v, path).toBe(true);
      expect(values(body, "data_delayed").length, path).toBe(values(plain, "data_delayed").length);
      // The preview's own expiry is built per request, so it is left out of the comparison.
      const rewritten = ["as_of", "data_delayed", "expires_at"];
      // AC-467: a preview's gate is rewritten too, to a block with exactly the delayed reason.
      const isPreview = path.endsWith("/paper-preview");
      if (isPreview) expect(body.gate, path).toEqual({ verdict: "block", reasons: [DELAYED] });
      const expected = isPreview ? { ...plain, gate: body.gate } : plain;
      expect(strip(body, rewritten), path).toEqual(strip(expected, rewritten));
    }
    // AC-467: that one reason is what the delayed idea's own preview (HDFCBANK) says in normal mode.
    use("normal");
    const delayed = await json("POST", "/api/v1/ideas/demo-hdfcbank/paper-preview");
    expect(delayed.gate.reasons).toEqual([DELAYED]);
    // AC-467: the low-evidence idea (INFY) is blocked with that reason too once the data is stale.
    use("stale");
    const infy = await json("POST", "/api/v1/ideas/demo-infy/paper-preview");
    expect(infy.gate).toEqual({ verdict: "block", reasons: [DELAYED] });
  });

  it("ac454 demo_scenarios_shape_responses: expire sets preview expiry 15 s after the current time", async () => {
    vi.useFakeTimers({ toFake: ["Date"] }); // a demo preview is stamped per request: both get one time
    use("normal");
    const plain = await json("POST", "/api/v1/ideas/demo-reliance/paper-preview");
    use("expire");
    const from = Date.now();
    const body = await json("POST", "/api/v1/ideas/demo-reliance/paper-preview");
    expectNear(body.expires_at, from, Date.now(), 15_000);
    expect(strip(body, ["expires_at"])).toEqual(strip(plain, ["expires_at"]));
  });

  it("ac465 demo_scenarios_cover_later_bodies: stale rewrites only as_of and data_delayed, at any depth", async () => {
    const src = later();
    use("stale", laterHandlers(src));
    const from = Date.now();
    const body = await json("GET", "/api/v1/later/q7");
    const to = Date.now();
    expect(values(body, "as_of")).toHaveLength(2);
    for (const v of values(body, "as_of")) expectNear(v, from, to, -MIN20);
    expect(values(body, "data_delayed")).toEqual([true, true]);
    const rewritten = ["as_of", "data_delayed"];
    expect(strip(body, rewritten)).toEqual(strip({ ...later().nested, id: "q7" }, rewritten));
    expect(await json("GET", "/api/v1/approvals")).toEqual(later().approvals);
    expect(src, "the sample objects are not edited").toEqual(later());
  });

  it("ac465 demo_scenarios_cover_later_bodies: expire rewrites only expiry, for every listed approval", async () => {
    const src = later();
    use("expire", laterHandlers(src));
    const from = Date.now();
    const body = await json("GET", "/api/v1/approvals");
    const to = Date.now();
    expect(values(body, "expires_at")).toHaveLength(2);
    for (const v of values(body, "expires_at")) expectNear(v, from, to, 15_000);
    expect(strip(body, ["expires_at"])).toEqual(strip(later().approvals, ["expires_at"]));
    expect(await json("GET", "/api/v1/later/q7")).toEqual({ ...later().nested, id: "q7" });
    expect(src).toEqual(later());
  });

  it.each(["stale", "expire"] as const)(
    "ac465 demo_scenarios_cover_later_bodies: %s keeps a handler's refusal as it is",
    async (s) => {
      use(s, laterHandlers());
      const res = await call("GET", "/api/v1/gone");
      expect(res.status).toBe(404);
      expect(await res.json()).toEqual({ status: 404, code: "not_found" });
    },
  );

  it("ac465 demo_scenarios_cover_later_bodies: fail covers a handler added later", async () => {
    let ran = 0;
    use("fail", [
      http.post("/api/v1/later/write", () => HttpResponse.json({ n: ++ran })),
      ...demoHandlers,
    ]);
    const res = await call("POST", "/api/v1/later/write");
    expect(res.status).toBe(503);
    expect((await res.json()).code).toBe("demo_unavailable");
  });

  it("ac465 demo_fail_keeps_session_route: only GET auth/me answers; every other /api request is a mocked 503", async () => {
    use("fail", laterHandlers());
    const sources: string[] = [];
    server.events.on("response:mocked", () => void sources.push("mocked"));
    const me = await call("GET", "/api/v1/auth/me");
    expect(me.status).toBe(200);
    expect(await me.json()).toMatchObject({ csrf_token: expect.any(String), mode: "paper" });
    const others: [string, string][] = [
      ...READS,
      ["GET", "/api/v1/status"],
      ["GET", "/api/v1/approvals"],
      ["GET", "/api/v1/killswitch"],
      ["GET", "/api/v1/alarms"],
      ["POST", "/api/v1/killswitch/engage"],
      ["POST", "/api/v1/killswitch/release"],
      ["POST", "/api/v1/approvals/appr-1/approve"],
    ];
    for (const [method, path] of others) {
      const res = await call(method, path);
      expect(res.status, `${method} ${path}`).toBe(503);
      expect((await res.json()).code, `${method} ${path}`).toBe("demo_unavailable");
    }
    expect(sources).toHaveLength(others.length + 1);
  });

  it.each(SCENARIOS)("ac465 demo_unknown_route_501_in_every_scenario: %s", async (s) => {
    use(s);
    let mocked = 0;
    server.events.on("response:mocked", () => void mocked++);
    const unknown: [string, string][] = [
      ["GET", "/api/v1/nope"],
      ["POST", "/api/v1/orders"],
      ["GET", "/api/v1/export.json"],
      ["GET", "/auth/x.js"],
      ["POST", "/auth/logout"],
    ];
    await Promise.all(
      unknown.map(async ([method, path]) => {
        const res = await call(method, path);
        expect(res.status, `${method} ${path}`).toBe(501);
        expect((await res.json()).code, `${method} ${path}`).toBe("not_in_demo");
      }),
    );
    expect(mocked).toBe(unknown.length);
  });
});
