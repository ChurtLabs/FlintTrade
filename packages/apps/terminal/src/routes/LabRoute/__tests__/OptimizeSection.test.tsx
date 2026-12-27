import { describe, it, expect, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import "@testing-library/jest-dom";

vi.mock("../BaselineWalkForwardCard", () => ({
  BaselineWalkForwardCard: () => <div>Baseline walk-forward</div>,
}));
import { OptimizeSection } from "../OptimizeSection";

describe("OptimizeSection", () => {
  it("shows the walk-forward card, with no placeholder and no overnight report", () => {
    render(<OptimizeSection />);

    expect(screen.getByText("Baseline walk-forward")).toBeInTheDocument();
    expect(screen.queryByText(/coming soon/i)).not.toBeInTheDocument();
    expect(screen.queryByText(/overnight/i)).not.toBeInTheDocument();
  });
});
