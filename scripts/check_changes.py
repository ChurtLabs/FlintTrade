"""Share conservative affected-surface selection between local checks and CI."""

from __future__ import annotations

import argparse
import fnmatch
import json
import os
import re
import subprocess
from collections.abc import Iterable, Sequence
from pathlib import Path, PurePosixPath
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[1]
SURFACES = ("code", "python", "terminal", "desktop", "rust", "desk", "docs", "dependencies")
PAUSE_FILE = REPO_ROOT / ".github" / "paused-checks.json"
_INERT = {".gitignore", ".gitattributes", ".editorconfig", ".github/workflows/status-report.yml"}
_DEPENDENCY_NAMES = {
    "pyproject.toml", "package.json", "Cargo.toml", "Cargo.lock", "uv.lock", "pnpm-lock.yaml",
    "pnpm-workspace.yaml", "requirements.lock", "requirements.txt", "brokers.lock",
    ".npmrc", ".pnpmfile.cjs", "pnpmfile.cjs", "uv.toml", "rust-toolchain", "rust-toolchain.toml",
    ".python-version", ".node-version", ".nvmrc",
}
_PYTHON_PACKAGES = {
    "core/core", "core/data", "core/historical", "core/indicators", "core/native", "core/ticks",
    "services/ai", "services/automation", "services/backtest", "services/ditto", "services/engine",
    "services/journal", "services/screener", "integrations/gateway", "integrations/webhooks",
}
_DOCUMENTATION_PACKAGES = _PYTHON_PACKAGES | {"apps/terminal", "apps/desktop", "core/design-system"}
# The Cargo workspace at the root (crates/, apps/, xtask/) and its policy
# files. A Cargo.toml or Cargo.lock change still selects every surface.
_RUST_WORKSPACE_DIRS = {"crates", "apps", "xtask"}
_RUST_WORKSPACE_FILES = {"deny.toml", "rustfmt.toml"}
# Tables of the Rust core (crates/core/src/orders/) that the terminal also
# reads, so a change to them must run the terminal's checks too.
_TERMINAL_READ_TABLES = {
    "crates/core/data/orders/order_rules.json",
    "crates/core/data/orders/indian_charges.json",
}
_TERMINAL_CONTRACT_INPUTS = {"docs/INVENTORY.md"}


# Workflows whose jobs or build settings the Test workflow uses: a change to one
# is tried on every surface. Any other workflow runs on its own.
_TEST_WORKFLOWS = {".github/workflows/test.yml", ".github/workflows/rust-cache.yml"}


# The Python app loads Rust through these binding crates.
_PYTHON_BINDING_CRATES = ("py", "backtest-py")


def _with_dependencies(start: Iterable[str], root: Path) -> frozenset[str]:
    """The named crates/ directories and every workspace crate they depend on."""
    crates = root / "crates"
    by_name: dict[str, str] = {}
    depends: dict[str, set[str]] = {}
    for manifest in sorted(crates.glob("*/Cargo.toml")):
        text = manifest.read_text(encoding="utf-8")
        name = None
        for line in text.splitlines():
            stripped = line.strip()
            if stripped.startswith("name") and "=" in stripped and name is None:
                name = stripped.split("=", 1)[1].strip().strip('"')
        if name:
            by_name[name] = manifest.parent.name
        depends[manifest.parent.name] = {
            line.split("=", 1)[0].strip()
            for line in text.splitlines()
            if line.strip().startswith("flinttrade-") and "=" in line
        }
    loaded: set[str] = set()
    pending = [crate for crate in start if (crates / crate).is_dir()]
    while pending:
        crate = pending.pop()
        if crate in loaded:
            continue
        loaded.add(crate)
        for dependency in depends.get(crate, ()):
            directory = by_name.get(dependency)
            if directory and directory not in loaded:
                pending.append(directory)
    return frozenset(loaded)


def python_loaded_crates(root: Path = REPO_ROOT) -> frozenset[str]:
    """The crates/ directories compiled into the Python app.

    The binding crates and every workspace crate they depend on, followed
    through each crate's Cargo.toml (development dependencies included, to
    stay conservative). A crate outside this set, such as the desk's or a
    broker's, never runs inside the Python app, so a change to it needs only
    the Rust checks.
    """
    return _with_dependencies(_PYTHON_BINDING_CRATES, root)


def desk_loaded_crates(root: Path = REPO_ROOT) -> frozenset[str]:
    """The crates/ directories compiled into the desk, followed the same way.

    The desk (apps/desk) is its own Cargo workspace; its manifest names the
    shared crates by path.
    """
    manifest = root / "apps" / "desk" / "Cargo.toml"
    if not manifest.is_file():
        return frozenset()
    named = re.findall(r'path = "\.\./\.\./crates/([^"/]+)"', manifest.read_text(encoding="utf-8"))
    return _with_dependencies(named, root)


def classify_paths(paths: Sequence[str], *, full: bool = False) -> dict[str, bool]:
    """Select the union of checks, expanding unknown or shared changes to all.

    ``python`` selects the package suites; repository invariants run separately
    even for documentation and frontend changes. This is deliberately a surface
    map, not a claim of a complete dependency graph between Python packages.
    """
    result = dict.fromkeys(SURFACES, full)
    if full:
        return result

    def select(*surfaces: str) -> None:
        for surface in surfaces:
            result[surface] = True

    for path in paths:
        parts = PurePosixPath(path).parts
        if not parts or path.startswith(("/", "\\")) or ".." in parts or "\\" in path:
            return dict.fromkeys(SURFACES, True)
        if path in _TERMINAL_CONTRACT_INPUTS:
            # Terminal source contracts also inspect the shared catalogue.
            select("python", "terminal")
        if path in _INERT or path.startswith((".local/", ".github/ISSUE_TEMPLATE/")):
            if path.startswith(".github/workflows/"):
                select("dependencies")
            continue
        if path in {"notice", "notice.generated", "LICENSE"}:
            select("dependencies")
            continue
        if parts[-1] in _DEPENDENCY_NAMES or ".cargo" in parts:
            return dict.fromkeys(SURFACES, True)
        # Package Markdown can be runtime input (AI skills, prompts and test
        # fixtures). Only a known package's root README is documentation.
        package_readme = (
            len(parts) == 4 and parts[-1] == "README.md"
            and "/".join(parts[1:3]) in _DOCUMENTATION_PACKAGES
        )
        if path.startswith(("docs/", "flinttrade-design/")) or (
            path.endswith(".md") and (parts[0] != "packages" or package_readme)
        ):
            select("docs")
            # crates/learn builds these pages in and tests their layout,
            # links and sums.
            if path.startswith(("docs/learn/", "docs/guide/")):
                select("rust")
            continue
        if path.startswith("packages/apps/terminal/"):
            # Python contracts inspect terminal API clients and fixtures.
            select("code", "python", "terminal")
            continue
        if path.startswith("packages/apps/desktop/"):
            # Desktop bootstrap helpers and their subprocess tests are Python.
            select("code", "python", "desktop")
            # Packaged install resources participate in frozen-install and
            # provenance assurance, even when the lockfiles do not change.
            if path.startswith(("packages/apps/desktop/resources/", "packages/apps/desktop/scripts/")):
                select("dependencies")
            continue
        if path.startswith("packages/core/design-system/"):
            select("code", "python", "terminal")
            continue
        if len(parts) >= 2 and parts[0] in _RUST_WORKSPACE_DIRS:
            select("code", "rust")
            if path.startswith("apps/desk/") or (parts[0] == "crates" and parts[1] in desk_loaded_crates()):
                select("desk")
            # The Python backend calls crates/ through flinttrade-py and
            # flinttrade-backtest-py (tick_engine) during the migration, so its
            # tests run on a change to any crate compiled into it. Other crates
            # (the desk's, the brokers', the host's) never run inside it.
            if parts[0] == "crates" and parts[1] in python_loaded_crates():
                select("python")
            if path in _TERMINAL_READ_TABLES:
                select("terminal")
            continue
        if path in _RUST_WORKSPACE_FILES:
            select("rust", "desk", "dependencies")
            continue
        if len(parts) >= 4 and parts[0] == "packages" and "/".join(parts[1:3]) in _PYTHON_PACKAGES:
            package = "/".join(parts[1:3])
            select("code", "python")
            if package in {"core/native", "core/ticks"}:
                select("rust")
            if package in {"core/core", "integrations/gateway", "services/engine"}:
                select("terminal")
            continue
        if len(parts) == 3 and path.startswith(".github/workflows/") and path not in _TEST_WORKFLOWS:
            # Their contracts are root tests, which always run.
            select("code", "dependencies")
            if path == ".github/workflows/desk.yml":
                select("desk")
            continue
        if len(parts) == 2 and parts[0] == "tests" and re.fullmatch(r"test_\w+\.py", parts[1]):
            # python-invariants runs every root test whatever is selected, and
            # nothing else imports one. Shared helpers and conftest.py do not
            # match and still select every surface.
            select("code", "dependencies")
            continue
        if len(parts) == 2 and parts[0] == "supply-chain":
            # Read only by the supply-chain audits and root tests.
            select("dependencies")
            continue
        # Shared test helpers, configuration, the Test workflow, install scripts and new packages can
        # affect contracts across languages; a guess here could hide a failure.
        return dict.fromkeys(SURFACES, True)
    return result


def changed_paths(
    base: str = "origin/main", head: str = "HEAD", *, include_worktree: bool = False, root: Path = REPO_ROOT,
) -> list[str] | None:
    """Read changed paths, including both sides of renames; None selects all.

    The PR merge-base range includes every change on the branch. Local checks
    optionally include staged, unstaged and non-ignored untracked files too.
    Git arguments are never interpreted by a shell.
    """
    if not base or not head or base.startswith("-") or head.startswith("-"):
        return None

    def git(*args: str) -> bytes:
        return subprocess.run(
            ["git", *args], cwd=root, check=True, capture_output=True, timeout=30,
        ).stdout

    try:
        base_sha = git("rev-parse", "--verify", f"{base}^{{commit}}").decode().strip()
        head_sha = git("rev-parse", "--verify", f"{head}^{{commit}}").decode().strip()
        names = git("diff", "--no-renames", "--name-only", "-z", f"{base_sha}...{head_sha}")
        if include_worktree:
            # Read index and working-copy changes independently: an unstaged
            # restoration can otherwise hide a change waiting in the index.
            names += git("diff", "--cached", "--no-renames", "--name-only", "-z", head_sha)
            names += git("diff", "--no-renames", "--name-only", "-z")
            names += git("ls-files", "--others", "--exclude-standard", "-z")
        return sorted({name.decode("utf-8", errors="surrogateescape") for name in names.split(b"\0") if name})
    except (OSError, subprocess.SubprocessError, UnicodeError):
        return None


def load_pause(path: Path = PAUSE_FILE) -> dict[str, Any]:
    """Read the pause switch; a missing file means nothing is paused."""
    if not path.is_file():
        return {"paused": False}
    pause = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(pause.get("paused"), bool):
        raise ValueError(f"{path.name} must set paused to true or false")
    return pause


def python_reached_only_through_rust(paths: Sequence[str]) -> bool:
    """Whether every path that selects Python is Rust compiled into it.

    The binding crates count as Python: a change to them can break any caller.
    """
    for path in paths:
        if not classify_paths([path])["python"]:
            continue
        parts = PurePosixPath(path).parts
        if parts[0] == "apps" or path in {"Cargo.toml", "Cargo.lock"}:
            continue
        if parts[0] == "crates" and parts[1] not in _PYTHON_BINDING_CRATES:
            continue
        return False
    return True


# Shards of the Python package tests for each selection. They follow the
# recorded test times.
PYTHON_SHARDS = {"all": 8, "wanted": 6, "rust": 1, "none": 0}


def ci_plan(
    surfaces: dict[str, bool], paths: Sequence[str], *, full: bool, pause: dict[str, Any],
) -> dict[str, str]:
    """Turn the changed surfaces into the jobs the Test workflow runs.

    While the switch in .github/paused-checks.json is on, pull requests and the
    merge queue leave out the checks that only cover code the Rust rewrite
    replaces. A full run (weekly or manual) ignores the switch.
    """
    paused = bool(pause["paused"]) and not full
    if not surfaces["python"]:
        python_tests = "none"
    elif not paused:
        python_tests = "all"
    else:
        python_tests = "rust" if python_reached_only_through_rust(paths) else "wanted"
    count = PYTHON_SHARDS[python_tests]
    plan = {name: str(selected).lower() for name, selected in surfaces.items()}
    plan["desktop"] = str(surfaces["desktop"] and not paused).lower()
    plan["widgets"] = str(surfaces["terminal"] and not paused).lower()
    plan["python_tests"] = python_tests
    plan["python_shard_count"] = str(count)
    plan["python_shards"] = json.dumps(list(range(count)))
    return plan


def python_test_runs(path: str, selection: str, pause: dict[str, Any]) -> bool:
    """Whether a package test file belongs to a selection made by ``ci_plan``."""
    def matches(key: str) -> bool:
        return any(fnmatch.fnmatchcase(path, pattern) for pattern in pause[key])

    if selection == "all":
        return True
    if matches("python_paused"):
        return False
    return selection == "wanted" or matches("python_for_rust_changes")


def main(argv: Sequence[str] | None = None) -> int:
    """Print the check plan and optionally expose booleans to GitHub Actions."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", default="origin/main")
    parser.add_argument("--head", default="HEAD")
    parser.add_argument("--full", action="store_true")
    parser.add_argument("--github-output", action="store_true")
    args = parser.parse_args(argv)
    paths = [] if args.full else changed_paths(args.base, args.head)
    surfaces = classify_paths(paths or [], full=args.full or paths is None)
    full = args.full or paths is None
    plan = ci_plan(surfaces, paths or [], full=full, pause=load_pause())
    print(json.dumps(plan, sort_keys=True))
    if args.github_output:
        output = os.environ.get("GITHUB_OUTPUT")
        if not output:
            parser.error("--github-output requires GITHUB_OUTPUT")
        with Path(output).open("a", encoding="utf-8") as stream:
            stream.writelines(f"{key}={value}\n" for key, value in plan.items())
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
