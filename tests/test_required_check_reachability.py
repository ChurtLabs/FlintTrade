"""Focused policy test: required Test workflow reachability for branch protection.

The Test workflow (and its check contexts) must never be entirely suppressed
by a top-level `pull_request.paths-ignore` when targeting protected branches
main or dev. Such suppression would cause the PR to omit the required check
contexts, leaving the PR deadlocked / blocked from normal merge under branch
protection (it cannot merge through normal branch protection).

Filtering for expensive lanes stays inside the `changed-surfaces` job and
per-job `if:` conditions (already present). This test only guards the
trigger-level reachability.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import textwrap

import pytest
from pathlib import Path

import yaml

from scripts.check_changes import PYTHON_SHARDS, ci_plan, classify_paths

_REPO_ROOT = Path(__file__).resolve().parents[1]
_WORKFLOW_PATH = _REPO_ROOT / ".github" / "workflows" / "test.yml"


def _normalise_on(doc: dict) -> dict:
    """Normalise the ``on:`` block (handles YAML 1.1 ``on`` -> True)."""
    raw = doc.get("on", doc.get(True))
    if raw is None:
        return {}
    if isinstance(raw, str):
        return {raw: None}
    if isinstance(raw, list):
        return {str(key): None for key in raw}
    if isinstance(raw, dict):
        return {str(key): value for key, value in raw.items()}
    return {}


def test_test_workflow_pull_request_trigger_has_no_paths_ignore():
    """Non-draft PRs to main/dev must always create the Test workflow run.

    Top-level paths-ignore under pull_request would cause the entire workflow
    (and therefore every job's check context) to be omitted for changes that
    only touch the ignored paths. This breaks branch-protection required checks.
    """
    doc = yaml.safe_load(_WORKFLOW_PATH.read_text(encoding="utf-8"))
    assert isinstance(doc, dict), "test.yml must parse to a mapping"

    on_block = _normalise_on(doc)
    assert "pull_request" in on_block, "Test workflow must declare a pull_request trigger"

    pr_config = on_block["pull_request"]
    if pr_config is None:
        pr_config = {}

    assert isinstance(pr_config, dict), "pull_request config must be a mapping"

    # The critical invariant: no top-level path filter on the PR trigger.
    # Either `paths-ignore` or a positive `paths:` list would omit the whole
    # Test workflow (and therefore every required check context) for PRs
    # outside that filter. push may keep its own; job-level if: remains for cost.
    for forbidden in ("paths-ignore", "paths"):
        assert forbidden not in pr_config, (
            f"pull_request trigger must not contain {forbidden}; "
            "otherwise PRs outside that filter skip the whole Test workflow "
            "and omit the required check contexts on main/dev."
        )

    # Sanity: still targets the protected branches
    branches = pr_config.get("branches", [])
    if isinstance(branches, str):
        branches = [branches]
    # Set containment (both main AND dev required; mutation-sensitive)
    required = {"main", "dev"}
    assert required.issubset(set(branches)), (
        f"pull_request.branches must contain both main and dev as a set; "
        f"got {branches}"
    )


def test_protected_branch_pushes_do_not_bypass_the_exhaustive_gate():
    document = yaml.safe_load(_WORKFLOW_PATH.read_text(encoding="utf-8"))
    triggers = _normalise_on(document)
    push = triggers["push"]
    # main lands only through the merge queue, whose run checks the exact code
    # that lands; dev still runs the gate on every push.
    assert "dev" in set(push["branches"])
    assert "merge_group" in triggers
    assert not {"paths", "paths-ignore"} & push.keys(), (
        "Protected-branch pushes must retain Site attribution and the full gate, including NOTICE/LICENSE changes"
    )


# Classifier behaviours are exercised against the shared implementation in
# test_check_changes.py; this file checks that the workflow uses that plan.

def _classify_script(job: dict) -> str:
    return next(step["run"] for step in job["steps"] if step.get("id") == "classify")


def test_classifier_outputs_reach_each_required_surface():
    jobs = yaml.safe_load(_WORKFLOW_PATH.read_text(encoding="utf-8"))["jobs"]
    classifier = jobs["changed-surfaces"]
    script = _classify_script(classifier)
    assert "scripts/check_changes.py" in script
    assert "--full --github-output" in script
    for name, surface in {
        "node-core-tests": "terminal", "node-widget-tests-1": "widgets",
        "node-widget-tests-2a": "widgets", "node-widget-tests-2b": "widgets",
        "node-widget-tests-3": "widgets", "rust-workspace": "rust", "desk": "desk",
        "electron-desktop-suite": "desktop",
    }.items():
        assert jobs[name]["needs"] == "changed-surfaces"
        assert f"needs.changed-surfaces.outputs.{surface} == 'true'" in jobs[name]["if"]
        assert "github.event.pull_request.draft != true" in jobs[name]["if"]
        assert surface in classifier["outputs"]


def test_golden_contracts_run_when_either_side_of_the_contract_changes():
    jobs = yaml.safe_load(_WORKFLOW_PATH.read_text(encoding="utf-8"))["jobs"]
    golden = jobs["golden-contracts"]
    assert golden["needs"] == "changed-surfaces"
    assert "github.event.pull_request.draft != true" in golden["if"]
    assert "needs.changed-surfaces.outputs.rust == 'true'" in golden["if"]
    assert "needs.changed-surfaces.outputs.python == 'true'" in golden["if"]


def test_browser_journeys_run_inside_a_terminal_lane():
    jobs = yaml.safe_load(_WORKFLOW_PATH.read_text(encoding="utf-8"))["jobs"]
    assert "terminal-e2e-infra-self-tests" not in jobs
    runs = "\n".join(step.get("run", "") for step in jobs["node-widget-tests-3"]["steps"])
    for required in ("e2e:infra:typecheck", "e2e:infra:lint", "playwright install --with-deps chromium",
                     "e2e/infra-self-tests.spec.ts", "e2e/workspace-lifecycle.spec.ts", "e2e:public-demo"):
        assert required in runs


def test_python_shards_follow_the_classifier():
    jobs = yaml.safe_load(_WORKFLOW_PATH.read_text(encoding="utf-8"))["jobs"]
    shards = jobs["python-shards"]
    assert shards["needs"] == "changed-surfaces"
    assert shards["if"] == (
        "github.event.pull_request.draft != true && needs.changed-surfaces.outputs.python_shard_count > 0"
    )
    assert shards["strategy"]["matrix"]["shard"] == "${{ fromJSON(needs.changed-surfaces.outputs.python_shards) }}"


def test_required_python_context_retains_all_packages_and_root_invariants():
    jobs = yaml.safe_load(_WORKFLOW_PATH.read_text(encoding="utf-8"))["jobs"]
    invariants = jobs["python-invariants"]
    assert "changed-surfaces" not in str(invariants.get("if", ""))
    runs = "\n".join(step.get("run", "") for step in invariants["steps"])
    assert "pytest tests/ scripts/__tests__/" in runs
    assert "ruff check packages/ tests/" in runs
    assert "--offline --days 0" in runs
    shards = jobs["python-shards"]
    assert shards["strategy"]["fail-fast"] is False
    run = next(step["run"] for step in shards["steps"] if step.get("name") == "Run Python package shard")
    for required in ("python -m pytest packages/*/*/tests/", "-p scripts.pytest_shard",
                     "--ft-shard-index=${{ matrix.shard }}",
                     "--ft-shard-count=${{ needs.changed-surfaces.outputs.python_shard_count }}",
                     "--ft-selection=${{ needs.changed-surfaces.outputs.python_tests }}",
                     "--ft-shard-durations=scripts/pytest_shard_durations.json",
                     "--timeout=60", "--timeout-method=thread"):
        assert required in run
    assert "--ignore" not in run and " -k " not in run and " -m " not in run.replace("python -m pytest", "pytest")
    # The matrix covers every index from 0 to count - 1 exactly once.
    for selection, count in PYTHON_SHARDS.items():
        pause = {"paused": selection != "all"}
        path = {"rust": "crates/core/src/lib.rs", "none": "README.md"}.get(selection, "conftest.py")
        plan = ci_plan(classify_paths([path]), [path], full=False, pause=pause)
        assert plan["python_tests"] == selection
        assert plan["python_shard_count"] == str(count)
        assert json.loads(plan["python_shards"]) == list(range(count))
    assert (_REPO_ROOT / "scripts" / "pytest_shard_durations.json").is_file()


def _gate(job: str, defaults: dict[str, str], values: dict[str, str]) -> subprocess.CompletedProcess[str]:
    """Run a summary job's script as the workflow would, with the given job results."""
    jobs = yaml.safe_load(_WORKFLOW_PATH.read_text(encoding="utf-8"))["jobs"]
    step = jobs[job]["steps"][0]
    script = textwrap.dedent("\n".join(step["run"].splitlines()[1:-1]))
    assert set(step["env"]) == set(defaults)
    return subprocess.run([sys.executable, "-c", script], capture_output=True, text=True, check=False,
                          env=os.environ | defaults | values)


def test_required_python_context_stands_for_every_python_check():
    jobs = yaml.safe_load(_WORKFLOW_PATH.read_text(encoding="utf-8"))["jobs"]
    gate = jobs["python-tests"]
    assert not {"name", "continue-on-error", "strategy"} & gate.keys()
    assert set(gate["needs"]) == {"changed-surfaces", "python-invariants", "python-shards"}
    assert gate["if"] == "always() && github.event.pull_request.draft != true"
    assert len(gate["steps"]) == 1, "python-tests must not hold a runner for anything but its summary"


@pytest.mark.parametrize("values,expected", [
    ({}, 0),
    ({"SHARD_COUNT": "1"}, 0),
    ({"SHARD_COUNT": "0", "SHARDS_RESULT": "skipped"}, 0),
    ({"SHARDS_RESULT": "skipped"}, 1),
    ({"SHARDS_RESULT": "failure"}, 1),
    ({"SHARDS_RESULT": "cancelled"}, 1),
    ({"INVARIANTS_RESULT": "failure"}, 1),
    ({"INVARIANTS_RESULT": "skipped"}, 1),
    ({"CLASSIFIER_RESULT": "failure"}, 1),
    ({"SHARD_COUNT": "", "SHARDS_RESULT": "skipped"}, 1),
    ({"SHARD_COUNT": "12"}, 1),
])
def test_required_python_context_fails_with_any_python_check(values, expected):
    result = _gate("python-tests", {"CLASSIFIER_RESULT": "success", "SHARD_COUNT": "8",
                                    "INVARIANTS_RESULT": "success", "SHARDS_RESULT": "success"}, values)
    assert result.returncode == expected, result.stdout + result.stderr


def _rust_gate(**values: str) -> subprocess.CompletedProcess[str]:
    return _gate("rust-ticks-tests", {
        "CLASSIFIER_RESULT": "success", "RUST": "true", "PYTHON": "true", "DESK": "true",
        "WORKSPACE_RESULT": "success", "GOLDEN_RESULT": "success", "DESK_RESULT": "success"}, values)


def test_required_rust_context_stands_for_every_rust_check():
    """rust-ticks-tests is the name branch protection knows; the others block through it."""
    jobs = yaml.safe_load(_WORKFLOW_PATH.read_text(encoding="utf-8"))["jobs"]
    gate = jobs["rust-ticks-tests"]
    assert "name" not in gate and "continue-on-error" not in gate
    assert set(gate["needs"]) == {"changed-surfaces", "rust-workspace", "golden-contracts", "desk"}
    assert gate["if"] == "always() && github.event.pull_request.draft != true"
    assert jobs["desk"]["uses"] == "./.github/workflows/desk.yml"
    assert "cargo nextest run --workspace" in str(jobs["rust-workspace"]["steps"])
    desk = yaml.safe_load((_WORKFLOW_PATH.parent / "desk.yml").read_text(encoding="utf-8"))
    assert "workflow_call" in _normalise_on(desk)
    commands = {step["name"]: step for step in desk["jobs"]["linux"]["steps"] if "name" in step}
    for name in ("rustfmt", "clippy (warnings are errors)", "Tests"):
        assert "if" not in commands[name]


@pytest.mark.parametrize("values,expected", [
    ({}, 0),
    ({"RUST": "false", "PYTHON": "false", "DESK": "false", "WORKSPACE_RESULT": "skipped",
      "GOLDEN_RESULT": "skipped", "DESK_RESULT": "skipped"}, 0),
    ({"RUST": "false", "DESK": "false", "WORKSPACE_RESULT": "skipped", "DESK_RESULT": "skipped"}, 0),
    ({"WORKSPACE_RESULT": "failure"}, 1),
    ({"WORKSPACE_RESULT": "skipped"}, 1),
    ({"GOLDEN_RESULT": "cancelled"}, 1),
    ({"DESK_RESULT": "failure"}, 1),
    ({"CLASSIFIER_RESULT": "failure"}, 1),
    ({"RUST": ""}, 1),
])
def test_required_rust_context_fails_with_any_rust_check(values, expected):
    result = _rust_gate(**values)
    assert result.returncode == expected, result.stdout + result.stderr


def test_python_workers_do_not_multiply_native_numerical_threads():
    jobs = yaml.safe_load(_WORKFLOW_PATH.read_text(encoding="utf-8"))["jobs"]
    from scripts.ft import PYTEST_NATIVE_THREAD_ENV

    assert len(PYTEST_NATIVE_THREAD_ENV) == 5
    assert set(PYTEST_NATIVE_THREAD_ENV.values()) == {"1"}
    for name in ("python-invariants", "python-shards"):
        # A subset: a job may also set variables that are not thread counts.
        assert PYTEST_NATIVE_THREAD_ENV.items() <= jobs[name]["env"].items()
    nightly = yaml.safe_load((_WORKFLOW_PATH.parent / "nightly-cross-platform.yml").read_text(encoding="utf-8"))
    assert all(nightly["env"].get(name) == value for name, value in PYTEST_NATIVE_THREAD_ENV.items())


@pytest.mark.parametrize("workflow", ["test.yml", "supply-chain.yml", "visual-a11y.yml"])
def test_protected_branch_runs_are_never_cancelled_by_a_newer_push(workflow):
    document = yaml.safe_load((_WORKFLOW_PATH.parent / workflow).read_text(encoding="utf-8"))
    assert document["concurrency"]["cancel-in-progress"] == "${{ github.event_name == 'pull_request' }}"


def test_required_electron_context_runs_on_every_pull_request():
    jobs = yaml.safe_load(_WORKFLOW_PATH.read_text(encoding="utf-8"))["jobs"]
    gate = jobs["electron-desktop-tests"]
    assert "name" not in gate
    assert set(gate["needs"]) == {"changed-surfaces", "electron-desktop-suite"}
    assert gate["if"] == "always() && github.event.pull_request.draft != true"
    assert "continue-on-error" not in gate
    assert [name for name, job in jobs.items() if job.get("name") == "electron-desktop-tests"] == []


@pytest.mark.parametrize("selected,suite,classification,expected", [
    ("true", "success", "success", 0),
    ("false", "skipped", "success", 0),
    ("true", "failure", "success", 1),
    ("true", "cancelled", "success", 1),
    ("true", "skipped", "success", 1),
    ("false", "success", "success", 1),
    ("false", "skipped", "failure", 1),
    ("", "skipped", "success", 1),
])
def test_electron_summary_propagates_every_suite_failure(selected, suite, classification, expected):
    jobs = yaml.safe_load(_WORKFLOW_PATH.read_text(encoding="utf-8"))["jobs"]
    step = jobs["electron-desktop-tests"]["steps"][0]
    script = textwrap.dedent("\n".join(step["run"].splitlines()[1:-1]))
    result = subprocess.run(
        [sys.executable, "-c", script], capture_output=True, text=True, check=False,
        env=os.environ | {"DESKTOP_REQUIRED": selected, "SUITE_RESULT": suite,
                          "CLASSIFIER_RESULT": classification},
    )
    assert result.returncode == expected, result.stdout + result.stderr
