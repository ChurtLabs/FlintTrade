#!/usr/bin/env python3
"""Enforce Identity H8: every commit on a contributor PR is GPG-signed with the
fingerprint declared in their CLA record (.github/cla-config.yml).

Failure modes:
  - PR author has no entry in cla-config.yml        -> unsigned_cla
  - contributor GPG key cannot be imported          -> key_import_failed
  - a PR commit has no/invalid GPG signature        -> unsigned_commit
  - a PR commit's GPG fingerprint != CLA fingerprint -> fingerprint_drift
  - declared cla_text_sha256 != current CLA.md hash  -> stale_cla_artefact

Bootstrap / founder handling:
  - The CI job runs this ONLY on external-fork pull_request events (see
    cla.yml `if:`, on pull_request_target). Push, schedule, dispatch, owner branches, and
    same-repo bot merges never reach the job.
  - If a listed contributor's record has no fingerprint and its notes record
    auto-attestation, the script exits 0. The repository owner is not used. External contributors must provide a
    fingerprinted record before merge.
  - When run with no PR context (local invocation, or CI push/schedule where the
    workflow `if:` was bypassed) it verifies what it can and exits 0. GITHUB_ACTOR
    is the pusher/merger in those events — not a CLA subject.

Sub-spec §9.3-§9.4; acceptance gate #13.
"""

from __future__ import annotations

import hashlib
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request

import yaml

REPO = pathlib.Path(__file__).resolve().parents[1]
CLA_CONFIG = REPO / ".github" / "cla-config.yml"
CLA_TEXT = REPO / "CLA.md"
_GITHUB_USER_RE = re.compile(r"^[a-z0-9](?:[a-z0-9-]{0,38})$")


def _git(*args: str, env: dict[str, str] | None = None) -> str:
    return subprocess.run(
        ["git", *args], cwd=REPO, capture_output=True, text=True, check=False, env=env
    ).stdout.strip()


class CommitRangeError(RuntimeError):
    pass


class KeyImportError(RuntimeError):
    pass


def _commit_range() -> list[str]:
    """Return the SHAs introduced by the PR, newest first.

    Uses GITHUB_BASE_REF when present (PR context); otherwise inspects only HEAD.
    """
    pr_head = os.environ.get("PR_HEAD_SHA", "").strip() or "HEAD"
    base = os.environ.get("GITHUB_BASE_REF")
    if base:
        # ensure the base ref is fetched; CI checks out with fetch-depth: 0
        merge_base = _git("merge-base", f"origin/{base}", pr_head)
        if pr_head == "HEAD" and not merge_base:
            merge_base = _git("rev-parse", f"origin/{base}")
        if merge_base:
            out = _git("rev-list", f"{merge_base}..{pr_head}")
            return [s for s in out.splitlines() if s]
        if pr_head != "HEAD":
            raise CommitRangeError(f"cannot find the merge base of origin/{base} and {pr_head}")
    head = _git("rev-parse", pr_head)
    return [head] if head else []


def _keyring_has_key(fp: str, env: dict[str, str] | None = None) -> bool:
    proc = subprocess.run(
        ["gpg", "--batch", "--list-keys", fp],
        capture_output=True,
        text=True,
        check=False,
        env=env,
    )
    return proc.returncode == 0


def _fetch_github_gpg_keys(actor: str) -> bytes:
    if not _GITHUB_USER_RE.match(actor):
        raise KeyImportError(f"invalid GitHub username for key fetch: {actor!r}")
    url = f"https://github.com/{actor}.gpg"
    req = urllib.request.Request(url, headers={"User-Agent": "flinttrade-cla-check"})
    try:
        with urllib.request.urlopen(req, timeout=15) as resp:  # noqa: S310
            data = resp.read()
    except (urllib.error.URLError, TimeoutError, OSError) as exc:
        raise KeyImportError(f"failed to fetch {url}: {exc}") from exc
    if not data.strip():
        raise KeyImportError(f"no public GPG keys published at {url}")
    return data


def _prepare_gpg_env(actor: str, fp: str) -> tuple[dict[str, str] | None, pathlib.Path | None]:
    """Ensure ``fp`` is available to ``git log`` signature verification.

    If the current keyring already has the key, return ``(None, None)``.
    Otherwise, import ``https://github.com/<actor>.gpg`` into an isolated
    temporary ``GNUPGHOME`` so CI runners can verify external fork commits
    without polluting any local developer keyring.
    """
    if _keyring_has_key(fp):
        return None, None
    key_bytes = _fetch_github_gpg_keys(actor)
    tmpdir = pathlib.Path(tempfile.mkdtemp(prefix="flinttrade-cla-gpg-"))
    os.chmod(tmpdir, 0o700)
    env = {**os.environ, "GNUPGHOME": str(tmpdir)}
    proc = subprocess.run(
        ["gpg", "--batch", "--import"],
        input=key_bytes,
        capture_output=True,
        check=False,
        env=env,
    )
    if proc.returncode != 0 or not _keyring_has_key(fp, env=env):
        shutil.rmtree(tmpdir, ignore_errors=True)
        stderr = proc.stderr.decode("utf-8", errors="replace").strip()
        raise KeyImportError(
            f"public key {fp} not found in https://github.com/{actor}.gpg"
            + (f" ({stderr})" if stderr else "")
        )
    return env, tmpdir


def _signature(sha: str, env: dict[str, str] | None = None) -> tuple[str, str]:
    """Return (status, fingerprint) for a commit. status is git's %G? code."""
    out = _git("log", "-1", "--format=%G?%x1f%GF", sha, env=env)
    if "\x1f" in out:
        status, fp = out.split("\x1f", 1)
        return status.strip(), fp.strip().upper()
    return (out.strip(), "")


def _norm_fp(fp: str) -> str:
    return fp.replace(" ", "").strip().upper()


def _resolve_pr_author() -> str:
    """Return the CLA subject, or empty when Identity H8 does not apply.

    ``PR_AUTHOR`` is the only authoritative subject. ``GITHUB_ACTOR`` on
    push/schedule/dispatch is the merger, scheduler, or bot (for example
    ``cursor[bot]`` after a squash-merge) and must not be treated as a
    contributor PR author. Local dry-runs without a GitHub event name may
    still use ``GITHUB_ACTOR``.
    """
    author = (os.environ.get("PR_AUTHOR") or "").strip()
    if author:
        return author.lower()
    event = (os.environ.get("GITHUB_EVENT_NAME") or "").strip().lower()
    if event and event not in ("pull_request", "pull_request_target"):
        return ""
    return (os.environ.get("GITHUB_ACTOR") or "").strip().lower()


def _config_path() -> pathlib.Path:
    override = os.environ.get("CLA_CONFIG_PATH", "").strip()
    return pathlib.Path(override) if override else CLA_CONFIG


def main() -> int:
    config_path = _config_path()
    if not config_path.exists():
        print(f"FAIL: {config_path} missing", file=sys.stderr)
        return 1
    cfg = yaml.safe_load(config_path.read_text(encoding="utf-8")) or {}
    contributors = {
        str(c.get("github_username", "")).lower(): c
        for c in cfg.get("contributors", [])
    }

    actor = _resolve_pr_author()
    if not actor:
        print("NOTE: no PR author in environment (local run or non-PR CI event); CLA binding not enforced")
        return 0

    record = contributors.get(actor)
    if record is None:
        print(
            f"FAIL (unsigned_cla): PR author {actor!r} has no entry in cla-config.yml. "
            f"They must sign CLA.md (GPG) and be ratified before merge.",
            file=sys.stderr,
        )
        return 1

    # cla_text_sha256 drift check (skipped when no signed hash is recorded)
    artefact = record.get("signed_artefact") or {}
    declared_hash = str(artefact.get("cla_text_sha256", ""))
    if declared_hash:
        current = hashlib.sha256(CLA_TEXT.read_bytes()).hexdigest()
        if current != declared_hash:
            print(
                f"FAIL (stale_cla_artefact): CLA.md sha256 {current} does not match the "
                f"signed value {declared_hash} for {actor}; re-sign the current CLA text.",
                file=sys.stderr,
            )
            return 1

    fp = _norm_fp(str(record.get("gpg_fingerprint", "")))
    if not fp and "auto-attestation" in str(record.get("notes", "")):
        print(
            f"NOTE: {actor} has an auto-attested CLA record; "
            "commit-signature binding not enforced."
        )
        return 0
    if not fp:
        print(
            f"FAIL (missing_gpg_fingerprint): PR author {actor!r} has a CLA "
            "record but no GPG fingerprint. External contributors must provide "
            "a fingerprinted CLA record before merge.",
            file=sys.stderr,
        )
        return 1

    if not cfg.get("require_gpg_signed_commits", True):
        print(f"NOTE: require_gpg_signed_commits disabled; skipping commit check for {actor}")
        return 0

    failures: list[str] = []
    try:
        commits = _commit_range()
    except CommitRangeError as exc:
        print(f"FAIL (commit_range): {exc}", file=sys.stderr)
        return 1
    if not commits:
        print("NOTE: no commits resolved for verification")
        return 0

    gpg_env: dict[str, str] | None = None
    gpg_tmpdir: pathlib.Path | None = None
    try:
        gpg_env, gpg_tmpdir = _prepare_gpg_env(actor, fp)
    except KeyImportError as exc:
        print(f"FAIL (key_import_failed): {exc}", file=sys.stderr)
        return 1

    try:
        for sha in commits:
            status, commit_fp = _signature(sha, env=gpg_env)
            # G = good signature, U = good with unknown validity (acceptable: key not in CI keyring)
            if status not in ("G", "U"):
                failures.append(f"unsigned_commit: {sha[:12]} signature status {status!r}")
                continue
            if commit_fp and not commit_fp.endswith(fp[-16:]):
                failures.append(
                    f"fingerprint_drift: {sha[:12]} signed by {commit_fp} != CLA fingerprint {fp}"
                )
    finally:
        if gpg_tmpdir is not None:
            shutil.rmtree(gpg_tmpdir, ignore_errors=True)

    if failures:
        for f in failures:
            print(f"FAIL: {f}", file=sys.stderr)
        return 1
    print(f"CLA GPG binding OK for {actor} ({len(commits)} commits verified)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
