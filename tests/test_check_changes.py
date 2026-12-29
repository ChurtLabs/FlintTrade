"""Selection preserves dependent checks and falls back to the full gate."""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
from pathlib import Path

import pytest

from scripts.check_changes import (
    SURFACES, changed_paths, ci_plan, classify_paths, desk_loaded_crates, load_pause, python_test_runs,
)

ROOT = Path(__file__).resolve().parents[1]
pytestmark = pytest.mark.unit


@pytest.mark.parametrize("path", ["README.md", "docs/setup.md"])
def test_docs_keep_invariants_without_package_suites(path: str) -> None:
    result = classify_paths([path])
    assert result["docs"]
    assert not any(result[key] for key in ("code", "python", "terminal", "desktop", "rust", "dependencies"))


@pytest.mark.parametrize("path", ["docs/learn/words.md", "docs/guide/first-day.md"])
def test_pages_the_app_carries_run_the_rust_tests(path: str) -> None:
    result = classify_paths([path])
    assert result["docs"] and result["rust"]
    assert not any(result[key] for key in ("code", "python", "terminal", "desktop", "dependencies"))


@pytest.mark.parametrize("path", [
    ".local/example", "notice", "LICENSE", ".gitignore", ".gitattributes", ".editorconfig",
    ".github/workflows/status-report.yml", ".github/ISSUE_TEMPLATE/config.yml",
])
def test_previous_inert_paths_stay_non_code_but_licence_checks_run(path: str) -> None:
    result = classify_paths([path])
    assert not result["code"]
    assert not any(result[key] for key in ("python", "terminal", "desktop", "rust"))
    if path in ("notice", "LICENSE"):
        assert result["dependencies"]


@pytest.mark.parametrize("path", [
    "new-unknown.file", "pyproject.toml", "uv.lock", "pnpm-lock.yaml", "package.json",
    "scripts/ft.py", "infra/scripts/install.sh", "tests/conftest.py", "conftest.py",
    ".github/workflows/test.yml", "packages/services/ai/pyproject.toml",
    ".cargo/config.toml", "packages/core/ticks/pyproject.toml",
    "rust-toolchain.toml", "packages/apps/terminal/.npmrc",
])
def test_uncertain_or_shared_changes_run_every_surface(path: str) -> None:
    assert all(classify_paths([path]).values())


@pytest.mark.parametrize("path", [
    ".github/workflows/release-please.yml", ".github/workflows/supply-chain.yml", "tests/test_workflow_policy.py",
    "supply-chain/cargo-deny-advisories.toml",
])
def test_changes_outside_the_app_leave_out_the_package_suites(path: str) -> None:
    result = classify_paths([path])
    assert result["dependencies"]
    assert not any(result[key] for key in ("python", "terminal", "desktop", "rust", "desk"))


def test_the_desk_workflow_runs_the_desk() -> None:
    result = classify_paths([".github/workflows/desk.yml"])
    assert result["desk"] and not result["python"]


@pytest.mark.parametrize("path", [
    ".github/workflows/rust-cache.yml", ".github/actions/setup/action.yml",
    "tests/lot_clock.py", "tests/fixtures/test_shape.py",
])
def test_inputs_of_the_test_workflow_and_shared_helpers_run_every_surface(path: str) -> None:
    assert all(classify_paths([path]).values())


def test_no_package_test_reads_a_root_test_module() -> None:
    # The selection above rests on this: root test files are not shared code.
    reader = re.compile(r"""^\s*(from|import) tests\.test_|["']tests["'] */ *["']test_|["']tests/test_""", re.MULTILINE)
    root_tests = {path.name for path in (ROOT / "tests").glob("test_*.py")}
    readers = [
        path for path in _package_tests()
        if reader.search(text := (ROOT / path).read_text(encoding="utf-8")) and any(name in text for name in root_tests)
    ]
    assert not readers


def test_known_python_leaf_does_not_build_unrelated_apps() -> None:
    result = classify_paths(["packages/services/journal/src/models.py"])
    assert result["python"] and result["code"]
    assert not any(result[key] for key in ("terminal", "desktop", "rust", "dependencies"))


@pytest.mark.parametrize("group", ["core/core", "integrations/gateway", "services/engine"])
def test_api_and_trading_python_changes_keep_terminal_contracts(group: str) -> None:
    result = classify_paths([f"packages/{group}/src/route.py"])
    assert result["python"] and result["terminal"]


def test_terminal_change_keeps_repository_guards() -> None:
    result = classify_paths(["packages/apps/terminal/src/widgets/orders/OrderPad.tsx"])
    assert result["terminal"] and result["code"]
    assert result["python"]


@pytest.mark.parametrize("path", [
    "packages/apps/terminal/src/services/api.ts",
    "packages/apps/terminal/src/__tests__/fixtures/positions.json",
    "packages/apps/desktop/resources/bootstrap/flinttrade-safe-rmtree.py",
    "packages/apps/desktop/tests/test_desktop_backend.py",
    "packages/services/ai/skills/order_safety.md",
    "packages/services/ai/tests/fixtures/prompt.md",
])
def test_runtime_inputs_keep_the_python_contract_and_bootstrap_suites(path: str) -> None:
    assert classify_paths([path])["python"]


def test_package_readme_remains_documentation() -> None:
    result = classify_paths(["packages/services/ai/README.md"])
    assert result["docs"]
    assert not result["python"]


@pytest.mark.parametrize("path", [
    "packages/services/ai/skills/README.md",
    "packages/services/ai/tests/fixtures/README.md",
    "packages/apps/terminal/src/README.md",
])
def test_nested_readme_keeps_runtime_and_source_contract_checks(path: str) -> None:
    assert classify_paths([path])["python"]


def test_nested_desktop_resource_readme_keeps_packaging_and_install_assurance() -> None:
    result = classify_paths(["packages/apps/desktop/resources/README.md"])
    assert result["python"] and result["desktop"] and result["dependencies"]


def test_unknown_package_readme_does_not_bypass_the_full_fallback() -> None:
    assert all(classify_paths(["packages/services/new-package/README.md"]).values())


@pytest.mark.parametrize("path", ["notice", "notice.generated", "LICENSE"])
def test_attribution_changes_keep_the_licence_checks(path: str) -> None:
    result = classify_paths([path])
    assert result["dependencies"]
    assert not any(result[key] for key in ("code", "python", "terminal", "desktop", "rust"))


def test_website_is_not_a_surface_of_this_repository() -> None:
    # The website moved to the FlintTrade-Website repository and checks itself there.
    assert "site" not in SURFACES
    assert all(classify_paths(["packages/apps/site/src/app/page.tsx"]).values())


def test_terminal_source_contracts_keep_their_cross_surface_inputs() -> None:
    result = classify_paths(["docs/INVENTORY.md"])
    assert result["terminal"] and result["python"]


def test_design_system_reaches_its_consuming_app() -> None:
    result = classify_paths(["packages/core/design-system/src/button.tsx"])
    assert result["terminal"]


@pytest.mark.parametrize("path", [
    "packages/core/ticks/python/tick_engine/__init__.py", "packages/core/native/python/flinttrade_native/__init__.py",
])
def test_rust_keeps_python_binding_checks(path: str) -> None:
    result = classify_paths([path])
    assert result["rust"] and result["python"]


@pytest.mark.parametrize("path", ["apps/desk/src/main.rs", "xtask/src/main.rs"])
def test_rust_workspace_sources_run_only_the_rust_lanes(path: str) -> None:
    result = classify_paths([path])
    assert result["rust"] and result["code"]
    assert not any(result[key] for key in ("python", "terminal", "desktop", "dependencies"))


@pytest.mark.parametrize("path", [
    "crates/core/src/lib.rs", "crates/py/src/lib.rs", "crates/backtest/src/lib.rs", "crates/backtest-py/src/lib.rs",
])
def test_crates_reach_the_python_lanes_through_the_bindings(path: str) -> None:
    result = classify_paths([path])
    assert result["rust"] and result["code"] and result["python"]
    assert not any(result[key] for key in ("terminal", "desktop", "dependencies"))


def test_native_package_keeps_rust_and_python_checks() -> None:
    result = classify_paths(["packages/core/native/python/flinttrade_native/__init__.py"])
    assert result["rust"] and result["python"]


@pytest.mark.parametrize(
    "path",
    [
        "crates/core/data/orders/order_rules.json",
        "crates/core/data/orders/indian_charges.json",
    ],
)
def test_tables_the_terminal_also_reads_run_every_reader(path: str) -> None:
    result = classify_paths([path])
    assert result["rust"] and result["python"] and result["terminal"]


def test_other_core_data_files_do_not_run_the_rust_checks() -> None:
    assert not classify_paths(["packages/core/core/src/flinttrade_core/data/other.json"])["rust"]


@pytest.mark.parametrize("path", ["deny.toml", "rustfmt.toml"])
def test_rust_policy_files_reach_rust_and_dependency_checks(path: str) -> None:
    result = classify_paths([path])
    assert result["rust"] and result["dependencies"]
    assert not any(result[key] for key in ("python", "terminal", "desktop"))


@pytest.mark.parametrize("path", ["Cargo.toml", "Cargo.lock", "crates/core/Cargo.toml", "rust-toolchain.toml"])
def test_rust_workspace_manifests_run_every_surface(path: str) -> None:
    assert all(classify_paths([path]).values())


def test_mixed_change_uses_the_union_and_full_override_is_exhaustive() -> None:
    paths = ["README.md", "packages/services/journal/src/models.py", "packages/apps/desktop/electron/main.ts"]
    result = classify_paths(paths)
    assert result["docs"] and result["python"] and result["desktop"]
    assert all(classify_paths(paths, full=True).values())
    assert set(classify_paths([])) == set(SURFACES)


def _git(root: Path, *args: str) -> str:
    return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True, text=True).stdout.strip()


@pytest.fixture
def repository(tmp_path: Path) -> Path:
    _git(tmp_path, "init", "--initial-branch=main")
    _git(tmp_path, "config", "user.email", "test@example.invalid")
    _git(tmp_path, "config", "user.name", "Test")
    (tmp_path / "old.py").write_text("# old\n", encoding="utf-8")
    _git(tmp_path, "add", "old.py")
    _git(tmp_path, "commit", "-m", "baseline")
    _git(tmp_path, "branch", "base")
    return tmp_path


def test_git_selection_includes_both_sides_of_rename_and_deletion(repository: Path) -> None:
    _git(repository, "mv", "old.py", "renamed.md")
    _git(repository, "commit", "-m", "rename")
    assert set(changed_paths("base", root=repository) or []) == {"old.py", "renamed.md"}
    _git(repository, "rm", "renamed.md")
    _git(repository, "commit", "-m", "delete")
    assert "old.py" in (changed_paths("base", root=repository) or [])


def test_local_selection_includes_staged_unstaged_and_untracked(repository: Path) -> None:
    (repository / "staged.md").write_text("staged", encoding="utf-8")
    _git(repository, "add", "staged.md")
    (repository / "old.py").write_text("unstaged", encoding="utf-8")
    (repository / "untracked.ts").write_text("new", encoding="utf-8")
    assert set(changed_paths("base", include_worktree=True, root=repository) or []) == {
        "staged.md", "old.py", "untracked.ts",
    }


def test_unstaged_restoration_cannot_hide_a_staged_change(repository: Path) -> None:
    original = (repository / "old.py").read_text(encoding="utf-8")
    (repository / "old.py").write_text("# staged change\n", encoding="utf-8")
    _git(repository, "add", "old.py")
    (repository / "old.py").write_text(original, encoding="utf-8")
    assert _git(repository, "diff", "HEAD", "--name-only") == ""
    assert changed_paths("base", include_worktree=True, root=repository) == ["old.py"]


def test_missing_base_returns_full_fallback(repository: Path) -> None:
    assert changed_paths("missing", root=repository) is None
    assert changed_paths("--help", root=repository) is None


def test_cli_unknown_base_writes_all_github_outputs(tmp_path: Path) -> None:
    output = tmp_path / "output"
    result = subprocess.run(
        [sys.executable, str(ROOT / "scripts/check_changes.py"), "--base", "unknown-base", "--github-output"],
        env=os.environ | {"GITHUB_OUTPUT": str(output)}, check=False, capture_output=True, text=True,
    )
    assert result.returncode == 0, result.stderr
    # An unknown base runs everything, whatever the pause switch says.
    assert json.loads(result.stdout) | dict.fromkeys(SURFACES, "true") == json.loads(result.stdout)
    assert set(output.read_text(encoding="utf-8").splitlines()) == {f"{key}=true" for key in SURFACES} | {
        "widgets=true", "python_tests=all", "python_shard_count=8", "python_shards=[0, 1, 2, 3, 4, 5, 6, 7]",
    }


def test_python_loaded_crates_follow_the_bindings_dependencies() -> None:
    from scripts.check_changes import python_loaded_crates

    loaded = python_loaded_crates()
    # The native extension trains and scores the signal model with Perpetual,
    # so crates/models runs inside the Python app.
    assert {"py", "backtest-py", "core", "store", "automation", "backtest", "models"} <= loaded
    assert not loaded & {"feed", "host", "studio", "golden", "datasets"}


@pytest.mark.parametrize("path", [
    "crates/feed/src/lib.rs", "crates/host/src/main.rs", "crates/studio/src/lib.rs",
    "apps/desk/desk/src/main.rs",
])
def test_rust_outside_the_python_app_skips_the_python_lanes(path: str) -> None:
    result = classify_paths([path])
    assert result["rust"] and result["code"]
    assert not result["python"]


def test_the_desk_is_checked_when_a_crate_it_uses_changes() -> None:
    assert {"core", "view", "feed", "store", "automation", "studio", "models"} <= desk_loaded_crates()
    for path in ("apps/desk/desk/src/main.rs", "crates/studio/src/lib.rs", "deny.toml"):
        assert classify_paths([path])["desk"]
    for path in ("crates/engine/src/lib.rs", "xtask/src/main.rs", "packages/services/journal/src/models.py"):
        assert not classify_paths([path])["desk"]


def _plan(*paths: str, paused: bool = True, full: bool = False) -> dict[str, str]:
    return ci_plan(classify_paths(paths, full=full), paths, full=full, pause={"paused": paused})


def test_the_pause_leaves_out_only_the_old_code_checks() -> None:
    plan = _plan("conftest.py")
    assert plan["widgets"] == plan["desktop"] == "false"
    assert plan["python_tests"] == "wanted"
    for kept in ("rust", "desk", "terminal", "python", "dependencies"):
        assert plan[kept] == "true"


@pytest.mark.parametrize("options", [{"paused": False}, {"full": True}])
def test_switching_the_pause_off_or_a_full_run_brings_every_check_back(options: dict[str, bool]) -> None:
    plan = _plan("conftest.py", **options)
    assert plan["widgets"] == plan["desktop"] == "true"
    assert plan["python_tests"] == "all"


@pytest.mark.parametrize("paths,selection", [
    (["crates/core/src/lib.rs", "docs/RUST.md"], "rust"),
    (["Cargo.lock"], "rust"),
    (["crates/py/src/lib.rs"], "wanted"),
    (["crates/core/src/lib.rs", "packages/services/journal/src/models.py"], "wanted"),
    (["pyproject.toml"], "wanted"),
    (["crates/host/src/main.rs"], "none"),
])
def test_paused_python_selection_follows_what_changed(paths: list[str], selection: str) -> None:
    assert _plan(*paths)["python_tests"] == selection


def test_the_switch_file_itself_runs_every_surface() -> None:
    assert all(classify_paths([".github/paused-checks.json"]).values())


def _package_tests() -> list[str]:
    return [path.relative_to(ROOT).as_posix() for path in ROOT.glob("packages/*/*/tests/**/test_*.py")]


def test_every_pause_pattern_still_matches_a_test_file() -> None:
    import fnmatch

    pause, files = load_pause(), _package_tests()
    for key in ("python_paused", "python_for_rust_changes"):
        dead = [pattern for pattern in pause[key] if not fnmatch.filter(files, pattern)]
        assert not dead, f"{key} patterns match nothing: {dead}"


@pytest.mark.parametrize("path", [
    "packages/core/core/tests/test_order_routes.py", "packages/core/core/tests/test_native_order_safety_v2.py",
    "packages/core/core/tests/test_protection_ingress.py", "packages/core/core/tests/test_emergency_dispatcher_wiring.py",
    "packages/core/core/tests/test_account_setup.py", "packages/core/core/tests/test_auth_routes.py",
    "packages/core/core/tests/test_indian_charges.py", "packages/core/core/tests/test_backup.py",
    "packages/core/data/tests/test_sandbox_engine.py", "packages/core/data/tests/test_practice_exits.py",
    "packages/services/engine/tests/test_safety_guards.py", "packages/services/journal/tests/test_pnl_tracker.py",
    "packages/integrations/gateway/tests/test_credentials.py",
    "packages/integrations/gateway/tests/brokers/test_upstox_order_contract_mapping.py",
])
def test_order_money_and_key_tests_are_never_paused(path: str) -> None:
    assert (ROOT / path).is_file()
    assert python_test_runs(path, "wanted", load_pause())


def test_order_engine_and_broker_packages_are_not_paused() -> None:
    pause = load_pause()
    kept = ("packages/services/engine/", "packages/integrations/gateway/", "packages/services/journal/",
            "packages/core/native/")
    assert not [path for path in _package_tests()
                if path.startswith(kept) and not python_test_runs(path, "rust", pause)]


def test_the_plugin_skips_paused_files_before_importing_them() -> None:
    paused = "packages/core/indicators/tests/test_utils.py"
    kept = "packages/services/journal/tests/test_pnl_tracker.py"
    result = subprocess.run(
        [sys.executable, "-m", "pytest", "packages/core/indicators/tests", kept, "-p", "scripts.pytest_shard",
         "--ft-selection=wanted", "--import-mode=importlib", "--collect-only", "-q", "-n", "0"],
        cwd=ROOT, check=False, capture_output=True, text=True, timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr
    assert kept in result.stdout and Path(paused).name not in result.stdout
