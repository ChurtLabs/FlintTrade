"""The release pull request's version step must work on a runner with an empty uv cache."""

from __future__ import annotations

import tomllib
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "release-please.yml"


def test_locked_packages_are_installed_before_the_lock_is_refreshed() -> None:
    # `uv lock` builds the metadata of these SDKs without isolation, so their
    # setuptools has to be in the environment already. A warm uv cache hides
    # the gap until uv.lock changes and the cache key with it.
    project = tomllib.loads((ROOT / "pyproject.toml").read_text(encoding="utf-8"))
    assert project["tool"]["uv"]["no-build-isolation-package"]

    workflow = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
    commands = [
        line.strip()
        for step in workflow["jobs"]["propagate-version"]["steps"]
        for line in step.get("run", "").splitlines()
    ]
    sync = "uv sync --frozen --no-install-workspace"
    assert sync in commands
    # The lock no longer matches the packages once the version is bumped.
    bump = next(i for i, line in enumerate(commands) if "scripts/apply-version.py" in line)
    assert commands.index(sync) < bump < commands.index("uv lock")


def test_an_ordinary_merge_does_not_refresh_the_release_pull_request() -> None:
    """Each refresh starts every check of that pull request again, ahead of the merge queue."""
    workflow = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
    triggers = workflow.get("on", workflow.get(True))
    assert {"schedule", "workflow_dispatch", "push"} == set(triggers)
    condition = workflow["jobs"]["release-please"]["if"]
    assert condition.startswith("github.event_name != 'push'")
    # Merging the release pull request must still create the release, also when
    # the queue lands it together with others in one push.
    assert "github.event.commits.*.message" in condition
    assert "'chore(main): release '" in condition
    for name, job in workflow["jobs"].items():
        assert name == "release-please" or "release-please" in job["needs"]


def test_a_release_starts_the_native_desk_installers_only() -> None:
    """The first release is the Rust desk; the Electron installers run by hand only."""
    workflow = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
    started = [
        word
        for job in workflow["jobs"].values()
        for step in job["steps"]
        for line in step.get("run", "").splitlines()
        if "gh workflow run" in line
        for word in line.split()
        if word.endswith(".yml")
    ]
    assert started == ["desk-installers.yml"]
