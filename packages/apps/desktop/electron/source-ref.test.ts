import { spawnSync } from "node:child_process";
import path from "node:path";
import { pathToFileURL } from "node:url";

import { describe, expect, it, vi } from "vitest";

import {
  MISSING_SOURCE_REF_MESSAGE,
  alignSourceWithPinnedRelease,
  describePinnedSourceRef,
  loadPinnedSourceRef,
  parsePinnedSourceRef,
} from "./source-ref";

const commit = "0123456789abcdef0123456789abcdef01234567";
const record = (overrides: Record<string, unknown> = {}): string =>
  JSON.stringify({ commit, schemaVersion: 1, tag: "v1.2.3", ...overrides });

describe("recorded FlintTrade source", () => {
  it("reads the commit and release tag the app was built from", () => {
    expect(parsePinnedSourceRef(record())).toEqual({ commit, tag: "v1.2.3" });
    expect(parsePinnedSourceRef(record({ tag: null }))).toEqual({ commit, tag: null });
    expect(parsePinnedSourceRef(record({ tag: "v1.2.3-rc.1" }))).toEqual({ commit, tag: "v1.2.3-rc.1" });
  });

  it.each([
    ["not JSON", "{"],
    ["an array", "[]"],
    ["an extra field", record({ branch: "main" })],
    ["a missing tag", JSON.stringify({ commit, schemaVersion: 1 })],
    ["another schema", record({ schemaVersion: 2 })],
    ["an abbreviated commit", record({ commit: commit.slice(0, 12) })],
    ["an uppercase commit", record({ commit: commit.toUpperCase() })],
    ["a branch name for a commit", record({ commit: "main" })],
    ["a branch name for a tag", record({ tag: "main" })],
    ["a tag without the v prefix", record({ tag: "1.2.3" })],
  ])("refuses a record with %s", (_label, text) => {
    expect(() => parsePinnedSourceRef(text)).toThrow(MISSING_SOURCE_REF_MESSAGE);
  });

  it("reports a missing or broken record as a load error rather than throwing", () => {
    expect(loadPinnedSourceRef(() => record())).toEqual({ ok: true, ref: { commit, tag: "v1.2.3" } });
    const missing = loadPinnedSourceRef(() => {
      throw Object.assign(new Error("ENOENT"), { code: "ENOENT" });
    });
    expect(missing).toMatchObject({ ok: false, error: expect.stringContaining("is missing") });
    expect(loadPinnedSourceRef(() => "{")).toMatchObject({ ok: false, error: expect.stringContaining("not valid JSON") });
  });

  it("names a release by tag and abbreviated commit", () => {
    expect(describePinnedSourceRef({ commit, tag: "v1.2.3" })).toBe("v1.2.3 (0123456789ab)");
    expect(describePinnedSourceRef({ commit, tag: null })).toBe("0123456789ab");
  });
});

describe("aligning the managed source after an app update", () => {
  const pinnedSource = { commit, tag: "v1.2.3" };
  const updater = (check: string, apply = "complete") => ({
    apply: vi.fn(async () => ({ status: apply })),
    check: vi.fn(async () => ({ status: check })),
  });

  it("does nothing when the managed source already runs the recorded commit", async () => {
    const fake = updater("available");
    await expect(alignSourceWithPinnedRelease({ activeRevision: commit, pinnedSource, updater: fake })).resolves.toBe("current");
    expect(fake.check).not.toHaveBeenCalled();
  });

  it("does nothing without a recorded commit or a known active revision", async () => {
    const fake = updater("available");
    await expect(alignSourceWithPinnedRelease({ activeRevision: "f".repeat(40), pinnedSource: undefined, updater: fake })).resolves.toBe("unpinned");
    await expect(alignSourceWithPinnedRelease({ activeRevision: undefined, pinnedSource, updater: fake })).resolves.toBe("unknown");
    expect(fake.check).not.toHaveBeenCalled();
  });

  it("moves an older managed source to the recorded commit through the staged updater", async () => {
    const fake = updater("available");
    await expect(alignSourceWithPinnedRelease({ activeRevision: "f".repeat(40), pinnedSource, updater: fake })).resolves.toBe("moved");
    expect(fake.check).toHaveBeenCalledTimes(1);
    expect(fake.apply).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["the check finds nothing to apply", updater("unavailable")],
    ["the staged update does not complete", updater("available", "failed")],
    ["the check throws", { apply: vi.fn(), check: vi.fn(async () => { throw new Error("offline"); }) }],
  ])("keeps the previous source running when %s", async (_label, fake) => {
    await expect(alignSourceWithPinnedRelease({ activeRevision: "f".repeat(40), pinnedSource, updater: fake })).resolves.toBe("not-moved");
  });
});

describe("recording the source at bundle time", () => {
  const writer = path.resolve(import.meta.dirname, "../scripts/write-source-ref.mjs");
  const head = "89abcdef0123456789abcdef0123456789abcdef";
  const record = (environment: Record<string, string>) => {
    const result = spawnSync(
      process.execPath,
      [
        "--input-type=module",
        "-e",
        `import { sourceRefFor } from ${JSON.stringify(pathToFileURL(writer).href)};
         process.stdout.write(JSON.stringify(sourceRefFor({ environment: JSON.parse(process.argv[1]), head: process.argv[2] })));`,
        JSON.stringify(environment),
        head,
      ],
      { encoding: "utf8" },
    );
    return result.status === 0 ? { ok: true, ref: JSON.parse(result.stdout) } : { ok: false, error: result.stderr };
  };

  it("records the checked-out commit and the release tag", () => {
    expect(record({})).toEqual({ ok: true, ref: { commit: head, schemaVersion: 1, tag: null } });
    expect(record({ FLINTTRADE_SOURCE_COMMIT: head, FLINTTRADE_SOURCE_TAG: "v2.0.0" })).toEqual({
      ok: true,
      ref: { commit: head, schemaVersion: 1, tag: "v2.0.0" },
    });
  });

  it.each([
    [{ FLINTTRADE_SOURCE_COMMIT: "f".repeat(40) }, /is not the checked-out HEAD/],
    [{ FLINTTRADE_SOURCE_COMMIT: "main" }, /full lowercase 40-character commit/],
    [{ FLINTTRADE_SOURCE_TAG: "main" }, /not a release tag/],
  ])("refuses to record a source other than the commit being bundled (%o)", (environment, message) => {
    expect(record(environment)).toMatchObject({ ok: false, error: expect.stringMatching(message) });
  });
});
