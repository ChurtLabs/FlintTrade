import { beforeEach, describe, expect, it } from "vitest";
import { releaseLayoutStatus, useLayoutStatusStore } from "../layoutStatusStore";

describe("layout status ownership", () => {
  beforeEach(() => useLayoutStatusStore.setState({ app: null, saved: null }));

  it("keeps the visible app's status when a hidden app releases", () => {
    useLayoutStatusStore.setState({ app: "terminal", saved: false });
    releaseLayoutStatus("settings");
    expect(useLayoutStatusStore.getState()).toEqual({ app: "terminal", saved: false });
  });

  it("clears the status when its owner releases", () => {
    useLayoutStatusStore.setState({ app: "terminal", saved: true });
    releaseLayoutStatus("terminal");
    expect(useLayoutStatusStore.getState()).toEqual({ app: null, saved: null });
  });
});
