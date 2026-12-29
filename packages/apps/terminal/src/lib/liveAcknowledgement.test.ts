import { beforeEach, describe, expect, it } from "vitest";

import {
  liveAcknowledgementVersion,
  pendingLiveAcknowledgement,
  recordLiveAcknowledgement,
} from "./liveAcknowledgement";

describe("Live acknowledgement", () => {
  beforeEach(() => localStorage.removeItem("flinttrade.liveAcknowledgement"));

  it("asks from its effective date, not before", () => {
    expect(pendingLiveAcknowledgement("2026-11-19")).toBe("");
    expect(pendingLiveAcknowledgement("2026-11-20")).toMatch(/^Orders will be sent from this computer/);
  });

  it("asks once, then only again when the text changes", () => {
    const text = pendingLiveAcknowledgement("2026-11-22");
    recordLiveAcknowledgement(text);
    expect(pendingLiveAcknowledgement("2026-11-22")).toBe("");
    localStorage.setItem("flinttrade.liveAcknowledgement", liveAcknowledgementVersion(`${text} (old)`));
    expect(pendingLiveAcknowledgement("2026-11-22")).toBe(text);
  });

  it("shows the undertaking the broker takes, in its own words", () => {
    expect(pendingLiveAcknowledgement("2026-11-22")).toContain(
      "“As a 'Tech Savvy Client' since we are developing our own algos using programming knowledge, " +
        "we shall have no recourse to the Investor Grievance mechanism of the Exchange in the event of " +
        "losses incurred on account of the logic of Algo used.”",
    );
  });
});
