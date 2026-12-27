import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import AccountsRoute from "../AccountsRoute";
vi.mock("@/components/account/AccountStatusPanel", () => ({ AccountStatusPanel: () => <div>Native account status</div> }));
vi.mock("@/components/account/BrokerRateLimitsPanel", () => ({ BrokerRateLimitsPanel: () => <div>Native rate limits</div> }));
describe("AccountsRoute", () => {
  it("shows the account list and rate limits, with no order copying", () => {
    render(<AccountsRoute />);
    expect(screen.getByRole("heading", { name: "Accounts" })).toBeInTheDocument();
    expect(screen.getByText("Native account status")).toBeInTheDocument();
    expect(screen.getByText("Native rate limits")).toBeInTheDocument();
    expect(screen.queryByText(/copying|mirror/i)).not.toBeInTheDocument();
  });
});
