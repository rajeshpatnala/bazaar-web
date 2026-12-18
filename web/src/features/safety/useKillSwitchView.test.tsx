import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import { delay, http } from "msw";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it } from "vitest";
import { setCsrfToken } from "../../api/client";
import { server } from "../../mocks/server";
import { useKillSwitchWrites } from "./queries";
import { useKillSwitchView } from "./useKillSwitchView";

afterEach(() => setCsrfToken(null));

describe("useKillSwitchView", () => {
  // A view that did not send the write must not go on showing the last read, such as OFF.
  it.each(["engage", "release"] as const)(
    "is UNKNOWN while another caller's %s is in flight",
    async (which) => {
      server.use(http.post(`/api/v1/killswitch/${which}`, () => delay("infinite")));
      setCsrfToken("test-token");
      const client = new QueryClient();
      const wrapper = ({ children }: { children: ReactNode }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      );
      const view = renderHook(() => useKillSwitchView(), { wrapper });
      const sender = renderHook(() => useKillSwitchWrites(), { wrapper });
      await waitFor(() => expect(view.result.current.badge.tag).toBe("OFF"));
      act(() => {
        if (which === "engage") sender.result.current.engage.mutate("");
        else sender.result.current.release.mutate({ phrase: "a phrase", engage_count: "boot.0" });
      });
      await waitFor(() => expect(view.result.current.state).toBe("sending"));
      expect(view.result.current.badge.tag).toBe("UNKNOWN");
      expect(view.result.current.readAt).toBe(0);
      client.clear();
    },
  );
});
