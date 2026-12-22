"""Pin the CLA workflow's safety rules.

`.github/workflows/cla.yml` runs on `pull_request_target`, so GitHub always uses
the base branch's copy and a fork can't edit the check to skip it. That trigger
also runs with the base repository's token, so the workflow must never run the
fork's code, must keep the token read-only and out of the checkout, must use no
secret, and must never put pull request text into a shell.
"""

from __future__ import annotations

import re
from pathlib import Path
from typing import Any

import yaml

_ROOT = Path(__file__).resolve().parents[1]
_CLA = _ROOT / ".github" / "workflows" / "cla.yml"
_SUPPLY_CHAIN = _ROOT / ".github" / "workflows" / "supply-chain.yml"

# Pull request values a contributor can choose freely. None of them may be
# written into a `run:` script, where the shell would read them as code.
_UNTRUSTED = re.compile(
    r"github\.event\.pull_request\.(title|body|head\.ref|head\.label|user\.login)"
    r"|github\.head_ref"
)


def _load(path: Path) -> dict[str, Any]:
    doc = yaml.safe_load(path.read_text(encoding="utf-8"))
    # PyYAML reads the bare key `on` as True.
    if True in doc and "on" not in doc:
        doc["on"] = doc.pop(True)
    return doc


def _steps() -> list[dict[str, Any]]:
    return _load(_CLA)["jobs"]["cla-gpg-binding"]["steps"]


def test_cla_runs_only_on_pull_request_target() -> None:
    triggers = _load(_CLA)["on"]
    assert set(triggers) == {"pull_request_target"}


def test_the_token_is_read_only_everywhere() -> None:
    doc = _load(_CLA)
    assert doc["permissions"] == {"contents": "read"}
    for job in doc["jobs"].values():
        assert job.get("permissions", {"contents": "read"}) == {"contents": "read"}


def test_only_the_base_branch_is_checked_out_without_the_token() -> None:
    checkouts = [s for s in _steps() if str(s.get("uses", "")).startswith("actions/checkout@")]
    assert len(checkouts) == 1
    with_ = checkouts[0]["with"]
    assert with_["ref"] == "${{ github.base_ref }}"
    assert with_["persist-credentials"] is False


def test_no_secret_is_used() -> None:
    assert "secrets." not in _CLA.read_text(encoding="utf-8")


def test_pull_request_text_never_reaches_a_shell() -> None:
    for step in _steps():
        run = step.get("run")
        if run is not None:
            assert "${{" not in run, f"expression inside a run script: {run!r}"
            assert not _UNTRUSTED.search(run)


def test_the_fork_code_is_fetched_but_never_checked_out_or_run() -> None:
    runs = [s["run"] for s in _steps() if "run" in s]
    fetches = [r for r in runs if r.startswith("git fetch")]
    assert len(fetches) == 1
    assert "refs/remotes/origin/pr-head" in fetches[0]
    for run in runs:
        assert "git checkout" not in run and "git switch" not in run
        assert "pr-head" not in run or run.startswith("git fetch")


def test_supply_chain_no_longer_carries_the_cla_job() -> None:
    assert "cla-gpg-binding" not in _load(_SUPPLY_CHAIN)["jobs"]
