#!/usr/bin/env node
// Record the FlintTrade source commit this shell is built from in
// dist/source-ref.json. electron-builder ships it as resources/source-ref.json;
// the shell checks out exactly that commit on first launch (electron/source-ref.ts).
//
// The commit is the repository HEAD the shell is bundled from. Release CI sets
// FLINTTRADE_SOURCE_COMMIT (which must equal HEAD, because the Rust wheels in
// the installer are built from that commit) and FLINTTRADE_SOURCE_TAG. A
// contributor can pin a local shell to another pushed commit by setting
// FLINTTRADE_SOURCE_COMMIT; HEAD must then be that commit too.

import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const COMMIT_PATTERN = /^[0-9a-f]{40}$/;
const TAG_PATTERN = /^v(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-[0-9A-Za-z.-]+)?$/;

const packageRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const repositoryRoot = resolve(packageRoot, "..", "..", "..");

export function sourceRefFor({ environment = process.env, head } = {}) {
  const headCommit = head ?? execFileSync("git", ["rev-parse", "--verify", "HEAD^{commit}"], {
    cwd: repositoryRoot,
    encoding: "utf8",
  }).trim();
  if (!COMMIT_PATTERN.test(headCommit)) {
    throw new Error("The repository HEAD could not be read as a full commit, so the shell cannot record its source.");
  }
  const requested = (environment.FLINTTRADE_SOURCE_COMMIT ?? "").trim();
  if (requested !== "" && !COMMIT_PATTERN.test(requested)) {
    throw new Error("FLINTTRADE_SOURCE_COMMIT must be a full lowercase 40-character commit.");
  }
  if (requested !== "" && requested !== headCommit) {
    throw new Error(
      `FLINTTRADE_SOURCE_COMMIT ${requested} is not the checked-out HEAD ${headCommit}; ` +
      "the shell must record the commit its resources and Rust wheels are built from.",
    );
  }
  const tag = (environment.FLINTTRADE_SOURCE_TAG ?? "").trim();
  if (tag !== "" && !TAG_PATTERN.test(tag)) {
    throw new Error(`FLINTTRADE_SOURCE_TAG is not a release tag such as v1.2.3: ${tag}.`);
  }
  return { commit: headCommit, schemaVersion: 1, tag: tag === "" ? null : tag };
}

export function writeSourceRef(options = {}) {
  const record = sourceRefFor(options);
  const target = resolve(packageRoot, "dist", "source-ref.json");
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, `${JSON.stringify(record, null, 2)}\n`);
  return { record, target };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const { record } = writeSourceRef();
  process.stdout.write(`Pinned the desktop source to ${record.tag ?? "untagged"} ${record.commit}.\n`);
}
