import { act, render, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createStore, Provider } from "jotai";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { tickAtomFamily } from "@/atoms/marketAtoms";
import { tickKeyFor } from "@/lib/market";
import { PracticePriceRelay } from "../PracticePriceRelay";

const api = vi.hoisted(() => ({ listPracticeWatched: vi.fn(), postPracticeMarks: vi.fn() }));
vi.mock("@/services/practiceExits", () => api);
const subscribed = vi.hoisted(() => vi.fn());
vi.mock("@/hooks/useWsBridge", () => ({ useTickSubscription: subscribed }));

function mount() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const refreshed = vi.spyOn(client, "invalidateQueries");
  const store = createStore();
  render(
    <QueryClientProvider client={client}>
      <Provider store={store}>
        <PracticePriceRelay />
      </Provider>
    </QueryClientProvider>,
  );
  return { refreshed, store };
}

describe("PracticePriceRelay", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    api.listPracticeWatched.mockResolvedValue([{ exchange: "NFO", symbol: "NIFTY29DEC2625950CE" }]);
    api.postPracticeMarks.mockResolvedValue(["SB-1"]);
  });

  it("reports a live price for a resting order and refreshes the book when it fills", async () => {
    const { refreshed, store } = mount();
    await waitFor(() => expect(subscribed).toHaveBeenCalledWith("NIFTY29DEC2625950CE", "NFO", "ltp"));
    expect(api.postPracticeMarks).not.toHaveBeenCalled();
    const atom = tickAtomFamily(tickKeyFor("NIFTY29DEC2625950CE", "NFO"));
    act(() => store.set(atom, { ltp: 101.5 } as never));
    await waitFor(() => expect(api.postPracticeMarks).toHaveBeenCalledWith({ "NFO:NIFTY29DEC2625950CE": 101.5 }));
    await waitFor(() => expect(refreshed).toHaveBeenCalledWith({ queryKey: ["orders"] }));
    expect(refreshed).toHaveBeenCalledWith({ queryKey: ["positions"] });
  });

  it("sends nothing without a price", async () => {
    const { store } = mount();
    await waitFor(() => expect(subscribed).toHaveBeenCalled());
    act(() => store.set(tickAtomFamily(tickKeyFor("NIFTY29DEC2625950CE", "NFO")), { ltp: 0 } as never));
    expect(api.postPracticeMarks).not.toHaveBeenCalled();
  });
});
