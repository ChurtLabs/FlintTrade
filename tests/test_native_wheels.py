"""The Rust extensions are a shipped, required part of FlintTrade.

The desktop shell carries prebuilt abi3 wheels for ``flinttrade-ticks`` and
``flinttrade-native`` and installs one only when the checkout's Rust inputs give
the digest recorded at release time (``flinttrade-native-wheels.py``). Docker
builds both wheels in a Rust stage. CI builds them with ``uv sync`` and the
tests that cover them fail, rather than skip, when an extension is missing.
"""

from __future__ import annotations

import importlib.util
import json
import re
import subprocess
import sys
import tomllib
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
HELPER = ROOT / "packages" / "apps" / "desktop" / "resources" / "bootstrap" / "flinttrade-native-wheels.py"
WORKFLOWS = ROOT / ".github" / "workflows"

pytestmark = pytest.mark.unit


def _helper():
    spec = importlib.util.spec_from_file_location("flinttrade_native_wheels", HELPER)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def _run(*arguments: str | Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, "-I", str(HELPER), *map(str, arguments)],
        capture_output=True,
        text=True,
        check=False,
    )


def _copy_inputs(destination: Path) -> None:
    helper = _helper()
    for details in helper.PACKAGES.values():
        for entry in details["inputs"]:
            for relative, path in helper._input_files(ROOT, entry):
                target = destination / relative
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(path.read_bytes())


def _bundle(tmp_path: Path) -> tuple[Path, Path]:
    source = tmp_path / "source"
    _copy_inputs(source)
    wheels = tmp_path / "native-wheels"
    wheels.mkdir()
    for name in ("flinttrade_ticks", "flinttrade_native"):
        (wheels / f"{name}-0.0.1-cp314-abi3-linux_x86_64.whl").write_bytes(name.encode())
    result = _run("manifest", "--source-root", source, "--wheel-dir", wheels, "--platform", "linux-x64")
    assert result.returncode == 0, result.stderr
    return source, wheels


@pytest.mark.parametrize(
    ("package", "directory", "bindings"),
    [
        ("flinttrade-ticks", "packages/core/ticks", "crates/backtest-py"),
        ("flinttrade-native", "packages/core/native", "crates/py"),
    ],
)
def test_inputs_cover_every_crate_each_wheel_builds_from(package: str, directory: str, bindings: str) -> None:
    """A change to any crate a wheel links must change that wheel's digest."""
    helper = _helper()
    inputs = set(helper.PACKAGES[package]["inputs"])
    maturin = tomllib.loads((ROOT / directory / "pyproject.toml").read_text(encoding="utf-8"))["tool"]["maturin"]
    assert maturin["manifest-path"] == f"../../../{bindings}/Cargo.toml"
    assert {f"{directory}/pyproject.toml", f"{directory}/python"} <= inputs
    # One Cargo workspace builds both wheels: its manifest, lock, toolchain and
    # Cargo configuration reach every wheel.
    assert {"Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml"} <= inputs
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["dependencies"]
    pending = [ROOT / bindings]
    seen: set[Path] = set()
    while pending:
        crate = pending.pop()
        if crate in seen:
            continue
        seen.add(crate)
        relative = crate.relative_to(ROOT).as_posix()
        assert relative in inputs or {f"{relative}/Cargo.toml", f"{relative}/src"} <= inputs, relative
        # Files a crate embeds sit beside its source.
        assert relative in inputs or not (crate / "data").exists() or f"{relative}/data" in inputs, relative
        manifest = tomllib.loads((crate / "Cargo.toml").read_text(encoding="utf-8"))
        for name, spec in manifest.get("dependencies", {}).items():
            # A workspace dependency's path is relative to the workspace root,
            # a crate's own path dependency to that crate.
            base = crate
            if isinstance(spec, dict) and spec.get("workspace"):
                spec = workspace[name]
                base = ROOT
            if isinstance(spec, dict) and "path" in spec:
                pending.append((base / spec["path"]).resolve())
        assert not (crate / "build.rs").exists() or relative in inputs
    for details in helper.PACKAGES.values():
        for entry in details["inputs"]:
            assert (ROOT / entry).exists(), entry


def test_digest_ignores_build_output_and_line_endings(tmp_path: Path) -> None:
    helper = _helper()
    source = tmp_path / "source"
    _copy_inputs(source)
    before = {name: helper.inputs_digest(source, name) for name in helper.PACKAGES}
    assert before == {name: helper.inputs_digest(ROOT, name) for name in helper.PACKAGES}

    package = source / "packages/core/ticks/python/tick_engine"
    (package / "tick_engine.abi3.so").write_bytes(b"\x7fELF")
    (package / "__pycache__").mkdir(exist_ok=True)
    (package / "__pycache__" / "x.pyc").write_bytes(b"cache")
    lib = source / "crates/core/src/lib.rs"
    lib.write_bytes(lib.read_bytes().replace(b"\n", b"\r\n"))
    assert {name: helper.inputs_digest(source, name) for name in helper.PACKAGES} == before

    # flinttrade-core reaches both wheels; each binding crate reaches only its own.
    lib.write_bytes(lib.read_bytes() + b"// changed\n")
    after = {name: helper.inputs_digest(source, name) for name in helper.PACKAGES}
    assert after["flinttrade-ticks"] != before["flinttrade-ticks"]
    assert after["flinttrade-native"] != before["flinttrade-native"]

    for bindings, changed, unchanged in (
        ("crates/backtest-py/src/lib.rs", "flinttrade-ticks", "flinttrade-native"),
        ("crates/py/src/lib.rs", "flinttrade-native", "flinttrade-ticks"),
    ):
        previous = {name: helper.inputs_digest(source, name) for name in helper.PACKAGES}
        path = source / bindings
        path.write_bytes(path.read_bytes() + b"// changed\n")
        current = {name: helper.inputs_digest(source, name) for name in helper.PACKAGES}
        assert current[changed] != previous[changed]
        assert current[unchanged] == previous[unchanged]


def test_select_returns_the_wheels_built_from_this_source(tmp_path: Path) -> None:
    source, wheels = _bundle(tmp_path)
    manifest = json.loads((wheels / "manifest.json").read_text(encoding="utf-8"))
    assert manifest["schemaVersion"] == 1
    assert [entry["module"] for entry in manifest["packages"]] == ["tick_engine", "flinttrade_native"]

    result = _run("select", "--manifest", wheels / "manifest.json", "--source-root", source)
    assert result.returncode == 0, result.stderr
    assert [Path(line).name for line in result.stdout.splitlines()] == sorted(
        path.name for path in wheels.glob("*.whl")
    )[::-1]


def test_select_reports_a_broken_install_when_any_wheel_comes_from_other_sources(tmp_path: Path) -> None:
    """The app runs the exact source it was built from, so a mismatch is a broken install, never a skip."""
    source, wheels = _bundle(tmp_path)
    (source / "crates/backtest/src/lib.rs").write_text("// newer\n", encoding="utf-8")

    result = _run("select", "--manifest", wheels / "manifest.json", "--source-root", source)
    assert result.returncode == 3
    assert result.stdout == ""
    assert "native wheel source mismatch (flinttrade-ticks)" in result.stderr
    assert "this FlintTrade install is broken" in result.stderr
    assert "Reinstall the FlintTrade app." in result.stderr


@pytest.mark.parametrize("tamper", ["wheel", "missing", "manifest-file", "manifest-module", "link"])
def test_select_refuses_a_bundle_that_differs_from_the_release(tmp_path: Path, tamper: str) -> None:
    source, wheels = _bundle(tmp_path)
    manifest_path = wheels / "manifest.json"
    wheel = next(wheels.glob("flinttrade_ticks-*.whl"))
    if tamper == "wheel":
        wheel.write_bytes(b"other")
    elif tamper == "missing":
        wheel.unlink()
    elif tamper == "link":
        wheel.unlink()
        wheel.symlink_to(next(wheels.glob("flinttrade_native-*.whl")))
    else:
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        if tamper == "manifest-file":
            manifest["packages"][0]["file"] = "../flinttrade_ticks-0.0.1-cp314-abi3-linux_x86_64.whl"
        else:
            manifest["packages"][0]["module"] = "os"
        manifest_path.write_text(json.dumps(manifest), encoding="utf-8")

    result = _run("select", "--manifest", manifest_path, "--source-root", source)
    assert result.returncode == 2
    assert result.stdout == ""
    assert "native wheel verification failed" in result.stderr


def test_check_imports_the_installed_extensions() -> None:
    """In this environment both extensions are built, so ``check`` passes for real."""
    helper = _helper()
    with pytest.MonkeyPatch.context() as patch:
        patch.setattr(
            helper,
            "select",
            lambda *_: [({"name": n, "module": d["module"]}, None) for n, d in helper.PACKAGES.items()],
        )
        assert helper._main(["check", "--manifest", "unused", "--source-root", "unused"]) == 0
        patch.setattr(helper, "select", lambda *_: [({"name": "x", "module": "flinttrade_missing_extension"}, None)])
        assert helper._main(["check", "--manifest", "unused", "--source-root", "unused"]) == 2


def test_both_extensions_are_installed_here() -> None:
    """A Python environment built by ``uv sync`` carries both extensions."""
    import flinttrade_native
    import tick_engine

    assert flinttrade_native.codes()
    assert tick_engine.TickSimulator


def test_extension_tests_fail_rather_than_skip_when_missing() -> None:
    """No test hides a missing extension behind a skip."""
    offenders = []
    for path in sorted((ROOT / "packages").glob("*/*/tests/**/*.py")):
        text = path.read_text(encoding="utf-8")
        if ("tick_engine" in text or "flinttrade_native" in text) and re.search(
            r"importorskip\(\s*['\"](tick_engine|flinttrade_native)|TICK_ENGINE_AVAILABLE|skipif\(\s*not is_tick_engine_available",
            text,
        ):
            offenders.append(path.relative_to(ROOT).as_posix())
    assert offenders == []


def _job_steps(workflow: str, job: str) -> list[dict]:
    document = yaml.safe_load((WORKFLOWS / workflow).read_text(encoding="utf-8"))
    return document["jobs"][job]["steps"]


@pytest.mark.parametrize(
    ("workflow", "job"),
    [
        ("test.yml", "python-invariants"),
        ("test.yml", "python-shards"),
        ("test.yml", "python-tests"),
    ],
)
def test_python_ci_installs_the_pinned_toolchain_before_building_the_extensions(workflow: str, job: str) -> None:
    steps = _job_steps(workflow, job)
    runs = [step.get("run", "") for step in steps]
    toolchain = next(index for index, run in enumerate(runs) if "rustup toolchain install" in run)
    sync = next(index for index, run in enumerate(runs) if run.startswith("uv sync --frozen"))
    assert toolchain < sync


def test_desktop_release_ships_verified_wheels_for_every_installer() -> None:
    release = yaml.safe_load((WORKFLOWS / "desktop-release.yml").read_text(encoding="utf-8"))
    wheels = yaml.safe_load((WORKFLOWS / "native-wheels.yml").read_text(encoding="utf-8"))
    triggers = wheels.get("on", wheels.get(True))
    assert set(triggers) == {"workflow_call", "workflow_dispatch"}

    call = release["jobs"]["native-wheels"]
    assert call["uses"] == "./.github/workflows/native-wheels.yml"
    assert call["with"]["ref"] == "${{ needs.validate.outputs.source_sha }}"
    build = release["jobs"]["build"]
    assert set(build["needs"]) == {"validate", "native-wheels"}
    build_labels = {entry["label"] for entry in build["strategy"]["matrix"]["include"]}
    wheel_labels = {entry["label"] for entry in wheels["jobs"]["build"]["strategy"]["matrix"]["include"]}
    assert build_labels == wheel_labels == {"macos-universal", "windows-x64", "linux-x64", "linux-arm64"}
    steps = build["steps"]
    names = [step.get("name", "") for step in steps]
    download = names.index("Download the prebuilt Rust extensions")
    assert names.index("Verify packaged Electron directory") > download
    assert build["env"]["FLINTTRADE_REQUIRE_NATIVE_WHEELS"] == "1"
    for step in steps[download:]:
        if "electron-builder" in step.get("run", ""):
            break
    else:
        pytest.fail("the installers are not built after the wheels are downloaded")

    # The installers record the exact commit the wheels were built from, and
    # first launch checks out only that commit.
    assert build["env"]["FLINTTRADE_SOURCE_COMMIT"] == "${{ needs.validate.outputs.source_sha }}"
    assert build["env"]["FLINTTRADE_SOURCE_TAG"] == "${{ inputs.tag }}"

    package = json.loads((ROOT / "packages/apps/desktop/package.json").read_text(encoding="utf-8"))["build"]
    assert {"from": "dist/source-ref.json", "to": "source-ref.json"} in package["extraResources"]
    for platform, source in (
        ("mac", "dist/native-wheels/darwin-universal"),
        ("win", "dist/native-wheels/win32-x64"),
        ("linux", "dist/native-wheels/linux-${arch}"),
    ):
        assert {"from": source, "to": "native-wheels"} in package[platform]["extraResources"]


def test_docker_builds_both_extensions_without_shipping_rust() -> None:
    dockerfile = (ROOT / "Dockerfile").read_text(encoding="utf-8")
    native, rest = dockerfile.split("AS native-builder", 1)[1].split("AS builder", 1)
    assert "uv build --wheel" in native
    for package in ("packages/core/ticks", "packages/core/native"):
        assert package in native
    builder, runtime = rest.split("FROM python:3.14-slim-trixie AS runtime", 1)
    assert "COPY --from=native-builder /native-wheels /native-wheels" in builder
    assert "uv pip install --system --no-cache --no-deps --no-index /native-wheels/*.whl" in builder
    for toolchain in ("rust-toolchain", "native-builder", "rustup", "cargo"):
        assert toolchain not in runtime
    assert 'python -c "import tick_engine, flinttrade_native"' in runtime

    channel = tomllib.loads((ROOT / "rust-toolchain.toml").read_text(encoding="utf-8"))["toolchain"]["channel"]
    assert f"FROM rust:{channel}-slim-trixie AS rust-toolchain" in dockerfile
    assert f"RUSTUP_TOOLCHAIN={channel}" in native
    ignored = (ROOT / ".dockerignore").read_text(encoding="utf-8").splitlines()
    for pattern in ("target", "**/target", ".venv", "**/*.so", "**/*.pyd"):
        assert pattern in ignored


def test_one_cargo_lock_and_one_toolchain_build_every_extension() -> None:
    """Both extensions build from the root Cargo workspace, with its one lock and toolchain file."""
    tracked = subprocess.run(
        ["git", "ls-files", "--", "*Cargo.lock", "*rust-toolchain.toml", "*rust-toolchain"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=True,
    ).stdout.split()
    # The desk builds a GPUI app with its own lock and toolchain.
    # The web spike keeps its own lock for Dioxus and Leptos and uses the root toolchain.
    # The desk's shared app for every NSH platform keeps its own lock too.
    assert sorted(tracked) == [
        "Cargo.lock",
        "apps/desk/Cargo.lock",
        "apps/desk/everywhere/Cargo.lock",
        "apps/desk/rust-toolchain.toml",
        "apps/web-spike/Cargo.lock",
        "rust-toolchain.toml",
    ]
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]
    assert workspace.get("exclude", []) == ["apps/desk", "apps/web-spike"]
