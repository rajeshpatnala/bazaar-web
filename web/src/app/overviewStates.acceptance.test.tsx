// Acceptance tests for BZ-LIVE slice 35a, the overview's unknown figures (AC-355, 357, 358).
// Waits target "Unknown", which only the awaited state renders. A shape refusal is named by its rule: the overview
// query rejects with code `bad_shape`, and each refused body differs from an accepted one by that one fault only.
import { act, screen, waitFor, within } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { describe, expect, it, vi } from "vitest";
import { overviewQuery } from "../features/overview/queries";
import { overviewFixture } from "../mocks/account";
import { server } from "../mocks/server";
import { DISCLAIMER } from "../shared/disclaimer";
import { renderApp } from "../test/render";

vi.setConfig({ testTimeout: 20_000 });

type J = Record<string, unknown>;
const serve = (over: J) =>
  server.use(
    http.get("/api/v1/overview", () => HttpResponse.json({ ...overviewFixture, ...over } as J)),
  );
const figure = (label: string) =>
  screen.getByText(label, { selector: "dt" }).nextElementSibling as HTMLElement;
const read = () => (overviewQuery.queryFn as () => Promise<unknown>)();
/** The refusing rule is the shape check, and the screen shows its error state with nothing of the answer. */
async function refused(over: J) {
  serve(over);
  await expect(read()).rejects.toMatchObject({ code: "bad_shape" });
  renderApp({ route: "/" });
  const error = await screen.findByText("Could not load the overview.", undefined, {
    timeout: 10_000,
  });
  expect(error).toBeVisible();
  expect(screen.queryByRole("heading", { name: /Practice account/ })).toBeNull();
  expect(screen.queryByText("Capital", { selector: "dt" })).toBeNull();
  expect(screen.queryByText("Unknown")).toBeNull();
}
async function accepted(over: J) {
  serve(over);
  await expect(read()).resolves.toMatchObject(JSON.parse(JSON.stringify(over)) as J);
}

describe("slice 35a overview unknown figure (AC-355)", () => {
  it("ac355 overview_unknown_figure_shows_reason: an unknown day P&L shows Unknown and why, never Rs 0", async () => {
    serve({ day_pnl: null, unknown_reasons: { day_pnl: "Prices need today's broker login." } });
    renderApp({ route: "/" });
    expect(await screen.findByText("Unknown")).toBeInTheDocument();
    const pnl = within(figure("Today's profit or loss"));
    expect(pnl.getByText("Unknown")).toBeInTheDocument();
    expect(pnl.getByText(/Prices need today's broker login\./)).toBeInTheDocument();
    expect(figure("Today's profit or loss").textContent).not.toMatch(/₹|\b0\b/);
    // The other figures still show, with their exact values.
    expect(figure("Capital").textContent).toBe("₹1,00,000.00");
    expect(figure("Open positions").textContent).toBe("1");
    expect(figure("Ideas to review").textContent).toBe("2");
    expect(figure("As of").textContent).toBe("19 Nov, 10:00 IST");
    expect(screen.getByText("PAPER", { selector: "h3 *" })).toBeInTheDocument();
    expect(screen.queryByText("Data delayed")).toBeNull();
    expect(screen.getByText(DISCLAIMER)).toBeVisible();
  });

  it("ac355 overview_unknown_figure_shows_reason: an unknown capital shows Unknown and why, day P&L still shows", async () => {
    serve({
      capital: null,
      unknown_reasons: { capital: "The account balance could not be read." },
    });
    renderApp({ route: "/" });
    expect(await screen.findByText("Unknown")).toBeInTheDocument();
    expect(
      within(figure("Capital")).getByText(/The account balance could not be read\./),
    ).toBeInTheDocument();
    expect(figure("Capital").textContent).not.toMatch(/₹|\b0\b/);
    expect(figure("Today's profit or loss").textContent).toBe("-₹350.00");
  });

  it("ac355 overview_unknown_figure_shows_reason: both unknown, each with its own reason; the delayed tag stays", async () => {
    serve({
      capital: null,
      day_pnl: null,
      data_delayed: true,
      unknown_reasons: { capital: "Capital reason text.", day_pnl: "Day reason text." },
    });
    renderApp({ route: "/" });
    expect(await screen.findAllByText("Unknown")).toHaveLength(2);
    expect(figure("Capital")).toHaveTextContent("Capital reason text.");
    expect(figure("Capital")).not.toHaveTextContent("Day reason text.");
    expect(figure("Today's profit or loss")).toHaveTextContent("Day reason text.");
    expect(screen.getByText("Data delayed")).toBeInTheDocument();
  });

  it.each([
    ["capital", "Capital"],
    ["day_pnl", "Today's profit or loss"],
  ])(
    "ac355 overview_unknown_reason_is_plain_text: markup in the %s reason stays text",
    async (field, label) => {
      const reason =
        '<img src=x onerror="alert(1)"> <a href="https://x.example">fix</a> https://x.example/login';
      serve({ [field]: null, unknown_reasons: { [field]: reason } });
      renderApp({ route: "/" });
      expect(await screen.findByText("Unknown")).toBeInTheDocument();
      expect(figure(label).textContent).toContain(reason);
      const card = screen.getByRole("region", { name: /Practice account/ });
      expect(card.querySelector("img")).toBeNull();
      // The card's one link is its own, to the ideas screen.
      expect([...card.querySelectorAll("a")].map((a) => a.getAttribute("href"))).toEqual([
        "/ideas",
      ]);
    },
  );

  it.each([
    ["no unknown_reasons key (the shared mock fixture)", {}],
    ["an empty unknown_reasons", { unknown_reasons: {} }],
  ])("ac355 ac357 overview_without_unknown_reasons_accepted: %s", async (_n, over) => {
    await accepted(over);
    renderApp({ route: "/" });
    expect(await screen.findByText("Capital", { selector: "dt" })).toBeInTheDocument();
    expect(figure("Capital").textContent).toBe("₹1,00,000.00");
    expect(figure("Today's profit or loss").textContent).toBe("-₹350.00");
    expect(figure("Open positions").textContent).toBe("1");
    expect(figure("Ideas to review").textContent).toBe("2");
    expect(screen.queryByText("Unknown")).toBeNull();
  });

  it.each([
    ["day_pnl 0.00", { day_pnl: "0.00" }],
    ["day_pnl -420.00", { day_pnl: "-420.00" }],
    ["day_pnl a gain", { day_pnl: "12.50" }],
    ["capital 0.00", { capital: "0.00" }],
    ["no open position and no idea", { open_positions: 0, ideas_today: 0 }],
    ["a reasoned unknown capital", { capital: null, unknown_reasons: { capital: "Why." } }],
    ["a reasoned unknown day_pnl", { day_pnl: null, unknown_reasons: { day_pnl: "Why." } }],
  ])("ac355 the shape check accepts %s (control for the refusals)", async (_n, over) => {
    await accepted(over);
  });
});

describe("slice 35a2 overview shape check refuses (AC-355)", () => {
  const why = { day_pnl: "Reason." };
  it.each([
    ["capital null, no unknown_reasons", { capital: null }],
    ["day_pnl null, no unknown_reasons", { day_pnl: null }],
    ["unknown_reasons null", { day_pnl: null, unknown_reasons: null }],
    ["unknown_reasons empty", { day_pnl: null, unknown_reasons: {} }],
    ["unknown_reasons a string", { day_pnl: null, unknown_reasons: "Reason." }],
    ["unknown_reasons an array", { day_pnl: null, unknown_reasons: ["Reason."] }],
    ["an empty reason", { day_pnl: null, unknown_reasons: { day_pnl: "" } }],
    ["a blank reason", { day_pnl: null, unknown_reasons: { day_pnl: "  " } }],
    ["a numeric reason", { day_pnl: null, unknown_reasons: { day_pnl: 1 } }],
    ["an object reason", { day_pnl: null, unknown_reasons: { day_pnl: { text: "Reason." } } }],
    [
      "only the other figure's reason",
      { day_pnl: null, unknown_reasons: { capital: "Wrong field." } },
    ],
    ["capital null, only day_pnl explained", { capital: null, unknown_reasons: why }],
    ["a reason for a present capital", { unknown_reasons: { capital: "Reason." } }],
    ["a reason for a present day_pnl", { unknown_reasons: why }],
    [
      "an extra reason beside a real one",
      { capital: null, unknown_reasons: { capital: "Reason.", ...why } },
    ],
  ])("ac355 overview_unknown_without_reason_rejected: %s", async (_n, over) => {
    await refused(over);
  });

  // `undefined` is dropped by JSON, so that field is missing from the answer.
  const SHOWN: [string, unknown][] = [
    ["as_of", 1],
    ["capital", 100000],
    ["day_pnl", -420],
    ["open_positions", "1"],
    ["ideas_today", "2"],
    ["regime", 3],
    ["execution_mode", true],
    ["data_delayed", "false"],
  ];
  it.each(
    SHOWN.flatMap(([field, wrong]): [string, string, J][] => [
      [field, "missing", { [field]: undefined }],
      [field, "null", { [field]: null }],
      [field, "wrong-typed", { [field]: wrong }],
    ]),
  )("ac355 overview_shape_rejects_missing_field: %s %s", async (_f, _how, over) => {
    await refused(over);
  });

  it.each(["as_of", "open_positions", "ideas_today", "regime", "execution_mode", "data_delayed"])(
    "ac355 overview_shape_rejects_missing_field: %s may not be unknown, even with a reason",
    async (field) => {
      await refused({ [field]: null, unknown_reasons: { [field]: "Reason." } });
    },
  );

  it.each(["capital", "day_pnl"])(
    "ac355 overview_shape_rejects_missing_field: %s missing (not null) is refused even with a reason",
    async (field) => {
      await refused({ [field]: undefined, unknown_reasons: { [field]: "Reason." } });
    },
  );

  it.each([
    ["capital", "100000"],
    ["capital", "1.5"],
    ["capital", "1.234"],
    ["capital", ""],
    ["capital", "-1.00"],
    ["capital", "-0.00"],
    ["capital", "+1.00"],
    ["day_pnl", "-420"],
    ["day_pnl", "1.5"],
    ["day_pnl", "1.234"],
    ["day_pnl", ""],
  ])(
    "ac355 overview_shape_rejects_missing_field: %s %j is not a known money figure",
    async (field, value) => {
      await refused({ [field]: value });
    },
  );
});

describe("slice 35a2 overview refetch (AC-355)", () => {
  /** A good answer on screen, then a refetch that gets `over`. */
  async function refetch(over: J) {
    serve({});
    const { client } = renderApp({ route: "/" });
    expect(await screen.findByText("-₹350.00")).toBeInTheDocument();
    serve(over);
    await act(() => client.invalidateQueries({ queryKey: overviewQuery.queryKey }));
  }

  it("ac355 overview_refetch_never_keeps_old_figure: a figure that became unknown drops its old amount", async () => {
    await refetch({ day_pnl: null, unknown_reasons: { day_pnl: "Reason." } });
    expect(await screen.findByText("Unknown")).toBeInTheDocument();
    expect(screen.queryByText("-₹350.00")).toBeNull();
    expect(figure("Capital").textContent).toBe("₹1,00,000.00");
  });

  it("ac355 overview_bad_refetch_drops_earlier_card: a contradictory answer leaves only the error", async () => {
    await refetch({ capital: "5.00", day_pnl: null });
    // The query client may retry first, so the error state can take a few seconds.
    expect(
      await screen.findByText("Could not load the overview.", undefined, { timeout: 10_000 }),
    ).toBeVisible();
    await waitFor(() => expect(screen.queryByText("Capital", { selector: "dt" })).toBeNull());
    for (const old of ["-₹350.00", "₹1,00,000.00", "₹5.00"])
      expect(screen.queryByText(old)).toBeNull();
    expect(screen.getByText(DISCLAIMER)).toBeVisible();
  });
});
