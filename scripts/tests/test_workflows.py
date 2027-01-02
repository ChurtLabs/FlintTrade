"""Rules every workflow keeps: least rights, a time limit, pinned actions, and no
scarce macOS or Windows runner on something that happens often."""

from __future__ import annotations

import re
from pathlib import Path
from typing import Any

import pytest
import yaml

FOLDER = Path(__file__).resolve().parents[2] / ".github" / "workflows"
WORKFLOWS = {path.name: yaml.safe_load(path.read_text(encoding="utf-8")) for path in sorted(FOLDER.glob("*.yml"))}
OFTEN = {"push", "pull_request", "pull_request_target", "merge_group"}
WEEKLY_OR_BY_HAND = "(github.event_name == 'schedule' || github.event_name == 'workflow_dispatch')"

every = pytest.mark.parametrize("name", WORKFLOWS)


def triggers(name: str) -> dict[str, Any]:
    # PyYAML reads the bare key `on` as True.
    return WORKFLOWS[name][True]


@every
def test_rights_and_time_limits_are_set(name: str) -> None:
    assert "permissions" in WORKFLOWS[name]
    for job in WORKFLOWS[name]["jobs"].values():
        assert "timeout-minutes" in job or "uses" in job


@every
def test_actions_are_pinned_to_a_commit(name: str) -> None:
    for action in re.findall(r"^\s*(?:- )?uses:\s*(\S+)", (FOLDER / name).read_text(encoding="utf-8"), re.M):
        assert action.startswith("./") or re.search(r"@[0-9a-f]{40}$", action), action


@every
def test_scarce_runners_wait_for_the_week_or_a_person(name: str) -> None:
    crons = [entry["cron"].split() for entry in triggers(name).get("schedule") or []]
    daily = any(day == "*" and weekday == "*" for _, _, day, _, weekday in crons)
    for job in WORKFLOWS[name]["jobs"].values():
        runners = str(job.get("runs-on")) + str(job.get("strategy"))
        if "macos" in runners or "windows" in runners:
            assert not daily
            assert not OFTEN & set(triggers(name)) or str(job.get("if", "")).startswith(WEEKLY_OR_BY_HAND)


def test_a_merge_waits_for_every_check() -> None:
    jobs = WORKFLOWS["test.yml"]["jobs"]
    assert set(jobs["all-checks"]["needs"]) == set(jobs) - {"all-checks"}
    assert jobs["all-checks"]["if"].startswith("always()")
