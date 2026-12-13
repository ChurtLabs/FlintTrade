// The FlintTrade source this shell runs is the exact commit it was built from.
//
// The release workflow (and every local bundle) records that commit, and the
// release tag when there is one, in `source-ref.json` beside the packaged
// resources. First launch checks out exactly that commit, and the prebuilt Rust
// extensions in `native-wheels/` were built from it, so the two always match.
// The backend source moves only when the app itself updates to a release that
// records a new commit; nothing follows a branch.

export const SOURCE_REF_FILE = "source-ref.json";
export const SOURCE_REF_SCHEMA_VERSION = 1;

const COMMIT_PATTERN = /^[0-9a-f]{40}$/;
const TAG_PATTERN = /^v(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-[0-9A-Za-z.-]+)?$/;

export const MISSING_SOURCE_REF_MESSAGE =
  "This FlintTrade app does not record the FlintTrade release it was built from, so it cannot choose a source " +
  "to run. Reinstall the app from an official release.";

export interface PinnedSourceRef {
  /** The full commit the app was built from; the only source it runs. */
  commit: string;
  /** The release tag naming that commit, or null for a build-only package. */
  tag: string | null;
}

export type PinnedSourceRefLoad =
  | { ok: true; ref: PinnedSourceRef }
  | { error: string; ok: false };

export function parsePinnedSourceRef(text: string): PinnedSourceRef {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    throw new Error(`${MISSING_SOURCE_REF_MESSAGE} (${SOURCE_REF_FILE} is not valid JSON.)`);
  }
  if (
    typeof value !== "object" ||
    value === null ||
    Array.isArray(value) ||
    Object.keys(value).sort().join(",") !== "commit,schemaVersion,tag"
  ) {
    throw new Error(`${MISSING_SOURCE_REF_MESSAGE} (${SOURCE_REF_FILE} has unexpected fields.)`);
  }
  const record = value as Record<string, unknown>;
  if (record.schemaVersion !== SOURCE_REF_SCHEMA_VERSION) {
    throw new Error(`${MISSING_SOURCE_REF_MESSAGE} (${SOURCE_REF_FILE} has an unsupported schema.)`);
  }
  if (typeof record.commit !== "string" || !COMMIT_PATTERN.test(record.commit)) {
    throw new Error(`${MISSING_SOURCE_REF_MESSAGE} (${SOURCE_REF_FILE} does not name a full lowercase commit.)`);
  }
  if (record.tag !== null && (typeof record.tag !== "string" || !TAG_PATTERN.test(record.tag))) {
    throw new Error(`${MISSING_SOURCE_REF_MESSAGE} (${SOURCE_REF_FILE} names an invalid release tag.)`);
  }
  return Object.freeze({ commit: record.commit, tag: record.tag as string | null });
}

/** Read the recorded source without throwing, so a broken install fails on the splash, not at launch. */
export function loadPinnedSourceRef(read: () => string): PinnedSourceRefLoad {
  let text: string;
  try {
    text = read();
  } catch {
    return { error: `${MISSING_SOURCE_REF_MESSAGE} (${SOURCE_REF_FILE} is missing.)`, ok: false };
  }
  try {
    return { ok: true, ref: parsePinnedSourceRef(text) };
  } catch (error) {
    return { error: error instanceof Error ? error.message : MISSING_SOURCE_REF_MESSAGE, ok: false };
  }
}

/** Short human label for logs and progress: the tag when there is one, else the abbreviated commit. */
export function describePinnedSourceRef(ref: PinnedSourceRef): string {
  return ref.tag ? `${ref.tag} (${ref.commit.slice(0, 12)})` : ref.commit.slice(0, 12);
}

export interface PinnedSourceUpdater {
  apply(): Promise<Readonly<{ status: string }>>;
  check(): Promise<Readonly<{ status: string }>>;
}

export type PinnedSourceAlignment = "current" | "moved" | "not-moved" | "unknown" | "unpinned";

/**
 * After the app updates itself, the managed source still holds the previous
 * release. Move it to the commit this shell records through the ordinary staged
 * source update (build, isolated health proof, drain, promotion, rollback). A
 * failure leaves the previous release running with the extensions built for it,
 * and the update state reports why.
 */
export async function alignSourceWithPinnedRelease(input: {
  activeRevision: string | undefined;
  pinnedSource: PinnedSourceRef | undefined;
  updater: PinnedSourceUpdater;
}): Promise<PinnedSourceAlignment> {
  if (!input.pinnedSource) return "unpinned";
  if (input.activeRevision === undefined) return "unknown";
  if (input.activeRevision === input.pinnedSource.commit) return "current";
  try {
    const checked = await input.updater.check();
    if (checked.status !== "available") return "not-moved";
    const applied = await input.updater.apply();
    return applied.status === "complete" ? "moved" : "not-moved";
  } catch {
    return "not-moved";
  }
}
