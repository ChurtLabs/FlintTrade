"""The desk's unsigned installers: SHA256SUMS.txt, names, version and workflow.

Covers scripts/check-sha256sums.py (the check that SHA256SUMS.txt matches
the artefacts beside it), the naming and version rules in
scripts/build-desk-installers.py, the trial of a finished installer in
scripts/try-desk-installer.py, apps/desk/packaging/installers.toml and
.github/workflows/desk-installers.yml. See docs/INSTALL.md.
"""

from __future__ import annotations

import hashlib
import importlib.util
import re
import sys
import tomllib
from pathlib import Path
from types import ModuleType

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[2]
WORKFLOW = ROOT / ".github" / "workflows" / "desk-installers.yml"
CONFIG = ROOT / "apps" / "desk" / "packaging" / "installers.toml"


def _load(name: str, filename: str) -> ModuleType:
    spec = importlib.util.spec_from_file_location(name, ROOT / "scripts" / filename)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


sums = _load("check_sha256sums", "check-sha256sums.py")
build = _load("build_desk_installers", "build-desk-installers.py")
trial = _load("try_desk_installer", "try-desk-installer.py")
update = _load("try_desk_update", "try-desk-update.py")


def _artefacts(folder: Path) -> dict[str, bytes]:
    files = {
        "FlintTrade-Desk-0.1.0-linux-x64.deb": b"deb bytes",
        "FlintTrade-Desk-0.1.0-linux-x64.AppImage": b"appimage bytes",
        "FlintTrade-Desk-0.1.0-win-x64-setup.exe": b"exe bytes",
    }
    for name, data in files.items():
        (folder / name).write_bytes(data)
    return files


# --- SHA256SUMS.txt -------------------------------------------------------


def test_written_sums_match_sha256sum_format_and_check_clean(tmp_path: Path) -> None:
    files = _artefacts(tmp_path)
    sums.write_sums(tmp_path)
    text = (tmp_path / "SHA256SUMS.txt").read_text(encoding="utf-8")
    expected = "".join(
        f"{hashlib.sha256(files[name]).hexdigest()}  {name}\n" for name in sorted(files)
    )
    assert text == expected
    assert sums.check_sums(tmp_path) == []
    assert sums.main([str(tmp_path)]) == 0


def test_binary_mode_lines_from_sha256sum_are_accepted(tmp_path: Path) -> None:
    files = _artefacts(tmp_path)
    lines = [f"{hashlib.sha256(data).hexdigest()} *{name}\n" for name, data in files.items()]
    (tmp_path / "SHA256SUMS.txt").write_text("".join(lines), encoding="utf-8")
    assert sums.check_sums(tmp_path) == []


def test_changed_artefact_fails(tmp_path: Path) -> None:
    _artefacts(tmp_path)
    sums.write_sums(tmp_path)
    (tmp_path / "FlintTrade-Desk-0.1.0-linux-x64.deb").write_bytes(b"swapped")
    assert sums.check_sums(tmp_path) == ["FlintTrade-Desk-0.1.0-linux-x64.deb does not match its SHA-256"]
    assert sums.main([str(tmp_path)]) == 1


def test_missing_artefact_fails(tmp_path: Path) -> None:
    _artefacts(tmp_path)
    sums.write_sums(tmp_path)
    (tmp_path / "FlintTrade-Desk-0.1.0-win-x64-setup.exe").unlink()
    assert sums.check_sums(tmp_path) == ["FlintTrade-Desk-0.1.0-win-x64-setup.exe is listed but missing"]


def test_unlisted_artefact_fails(tmp_path: Path) -> None:
    _artefacts(tmp_path)
    sums.write_sums(tmp_path)
    (tmp_path / "extra.dmg").write_bytes(b"not summed")
    assert sums.check_sums(tmp_path) == ["extra.dmg is not listed in SHA256SUMS.txt"]


def test_missing_sums_file_fails(tmp_path: Path) -> None:
    _artefacts(tmp_path)
    assert sums.check_sums(tmp_path) == [f"SHA256SUMS.txt is missing from {tmp_path}"]


@pytest.mark.parametrize(
    "line",
    [
        "not a sum line",
        "ABCDEF" + "0" * 58 + "  upper-case.deb",
        "0" * 63 + "  short.deb",
        "0" * 64 + "  ../outside.deb",
        "0" * 64 + "  nested/file.deb",
    ],
)
def test_malformed_or_escaping_lines_fail(tmp_path: Path, line: str) -> None:
    (tmp_path / "SHA256SUMS.txt").write_text(line + "\n", encoding="utf-8")
    problems = sums.check_sums(tmp_path)
    assert problems
    assert any("line 1" in problem for problem in problems)


def test_duplicate_line_fails(tmp_path: Path) -> None:
    (tmp_path / "a.deb").write_bytes(b"a")
    digest = hashlib.sha256(b"a").hexdigest()
    (tmp_path / "SHA256SUMS.txt").write_text(f"{digest}  a.deb\n{digest}  a.deb\n", encoding="utf-8")
    assert sums.check_sums(tmp_path) == ["a.deb is listed more than once"]


def test_empty_sums_and_empty_folder_fail(tmp_path: Path) -> None:
    (tmp_path / "SHA256SUMS.txt").write_text("", encoding="utf-8")
    assert sums.check_sums(tmp_path) == ["SHA256SUMS.txt lists no artefacts"]
    with pytest.raises(ValueError):
        sums.render_sums(tmp_path)
    assert sums.main([str(tmp_path), "--write"]) == 1


# --- names and version ----------------------------------------------------


@pytest.mark.parametrize(
    ("triple", "fmt", "name"),
    [
        ("x86_64-unknown-linux-gnu", "deb", "FlintTrade-Desk-0.1.0-linux-x64.deb"),
        ("x86_64-unknown-linux-gnu", "appimage", "FlintTrade-Desk-0.1.0-linux-x64.AppImage"),
        ("x86_64-pc-windows-msvc", "nsis", "FlintTrade-Desk-0.1.0-win-x64-setup.exe"),
        ("aarch64-apple-darwin", "dmg", "FlintTrade-Desk-0.1.0-mac-arm64.dmg"),
        ("x86_64-apple-darwin", "dmg", "FlintTrade-Desk-0.1.0-mac-x64.dmg"),
    ],
)
def test_canonical_names(triple: str, fmt: str, name: str) -> None:
    assert build.canonical_name("0.1.0", triple, fmt) == name


@pytest.mark.parametrize(
    ("triple", "fmt"),
    [("x86_64-unknown-linux-gnu", "dmg"), ("x86_64-pc-windows-msvc", "deb"), ("aarch64-apple-darwin", "msi")],
)
def test_formats_stay_on_their_own_system(triple: str, fmt: str) -> None:
    with pytest.raises(ValueError):
        build.canonical_name("0.1.0", triple, fmt)


def test_version_comes_from_the_version_file(tmp_path: Path) -> None:
    good = tmp_path / "VERSION"
    good.write_text("0.1.0\n", encoding="utf-8")
    assert build.release_version(good) == "0.1.0"
    good.write_text("0.1.0-beta.2\n", encoding="utf-8")
    assert build.release_version(good) == "0.1.0-beta.2"
    for bad in ("v0.1.0", "01.0.0", "next"):
        good.write_text(bad, encoding="utf-8")
        with pytest.raises(ValueError):
            build.release_version(good)
    # The repository's own VERSION is readable.
    assert build.release_version()


def test_packager_config_is_unsigned_and_absolute(tmp_path: Path) -> None:
    licences = tmp_path / "THIRD-PARTY.txt"
    licences.write_text("MIT", encoding="utf-8")
    config = build.packager_config("0.1.0", "x86_64-unknown-linux-gnu", tmp_path / "bin", tmp_path / "out", licences)
    assert config["version"] == "0.1.0"
    # The desk finds its engine by this name, beside itself.
    assert config["binaries"] == [
        {"path": "flinttrade-desk", "main": True},
        {"path": "flinttrade-host", "main": False},
        {"path": "flinttrade-script", "main": False},
    ]
    launch = (ROOT / "apps" / "desk" / "core" / "src" / "engine" / "launch.rs").read_text(encoding="utf-8")
    assert 'const PROGRAM: &str = "flinttrade-host";' in launch
    for icon in config["icons"]:
        assert Path(icon).is_absolute() and Path(icon).is_file(), icon
    for resource in config["resources"]:
        assert Path(resource["src"]).is_file(), resource
    assert Path(config["nsis"]["installer-icon"]).is_file()
    with CONFIG.open("rb") as handle:
        settings = tomllib.load(handle)

    def keys(table: dict) -> set[str]:
        found = set(table)
        for value in table.values():
            if isinstance(value, dict):
                found |= keys(value)
        return found

    signing = {"signing-identity", "certificate-thumbprint", "sign-command", "digest-algorithm", "timestamp-url"}
    assert not keys(settings) & signing
    assert config["windows"]["allow-downgrades"] is True
    assert "appdata-paths" not in config.get("nsis", {})


def test_debian_package_name_is_the_one_the_guide_removes() -> None:
    with CONFIG.open("rb") as handle:
        settings = tomllib.load(handle)
    assert settings["deb"]["package-name"] == "flinttrade-desk"
    guide = (ROOT / "docs" / "INSTALL.md").read_text(encoding="utf-8")
    assert "sudo apt remove flinttrade-desk" in guide


def test_packager_is_pinned_the_same_everywhere() -> None:
    workflow = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
    assert workflow["env"]["CARGO_PACKAGER_VERSION"] == build.PACKAGER_VERSION
    assert re.fullmatch(r"\d+\.\d+\.\d+", build.PACKAGER_VERSION)


# --- workflow -------------------------------------------------------------


def _triggers(document: dict) -> dict:
    return document.get("on", document.get(True, {}))


def test_workflow_runs_only_on_releases_and_by_hand() -> None:
    workflow = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
    assert set(_triggers(workflow)) == {"release", "workflow_dispatch"}
    assert _triggers(workflow)["release"] == {"types": ["published"]}
    assert set(_triggers(workflow)["workflow_dispatch"]["inputs"]) == {"tag", "expected_sha"}


def test_tagged_build_is_checked_against_the_tag_commit() -> None:
    workflow = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
    run = "\n".join(step.get("run", "") for step in workflow["jobs"]["validate"]["steps"])
    assert 'tr -d \'\\r\\n\' < VERSION' in run
    assert '"$RELEASE_TAG" != "v$VERSION"' in run
    assert '"$GITHUB_REF" != "refs/tags/$RELEASE_TAG"' in run
    assert '"$TAG_COMMIT" != "$EXPECTED_SHA"' in run
    # validate checks the tag against this run's own commit, and the build
    # jobs check out exactly that commit.
    assert 'echo "source_sha=$GITHUB_SHA" >> "$GITHUB_OUTPUT"' in run
    source = "${{ github.sha }}"
    for job in ("build", "checksums"):
        checkout = workflow["jobs"][job]["steps"][0]
        assert checkout["uses"].startswith("actions/checkout@")
        assert checkout["with"]["ref"] == source


def test_release_please_dispatches_the_desk_installers_on_the_new_tag() -> None:
    # A release made with GITHUB_TOKEN starts no `release` workflow, so the
    # tagged build only happens if Release Please dispatches it.
    release_please = yaml.safe_load(
        (ROOT / ".github" / "workflows" / "release-please.yml").read_text(encoding="utf-8")
    )
    job = release_please["jobs"]["dispatch-desk-installers"]
    assert job["needs"] == "release-please"
    assert job["if"] == "needs.release-please.outputs.releases_created == 'true'"
    step = job["steps"][0]
    assert step["env"]["EXPECTED_SHA"] == "${{ needs.release-please.outputs.sha }}"
    assert "gh workflow run desk-installers.yml" in step["run"]
    assert '--ref "$RELEASE_TAG"' in step["run"]
    assert '-f expected_sha="$EXPECTED_SHA"' in step["run"]


def test_workflow_pins_every_action_by_full_commit() -> None:
    uses = re.findall(r"uses:\s*(\S+)", WORKFLOW.read_text(encoding="utf-8"))
    assert uses
    for action in uses:
        assert re.fullmatch(r"[\w.-]+/[\w./-]+@[0-9a-f]{40}", action), action


def test_workflow_reads_no_secrets_and_only_a_release_tag_can_write() -> None:
    text = WORKFLOW.read_text(encoding="utf-8")
    assert "secrets." not in text
    workflow = yaml.safe_load(text)
    assert workflow["permissions"] == {"contents": "read"}
    # What builds the installers can write nothing. Only the last job can, on
    # a release tag: it runs none of the repository's code.
    writes = {name for name, job in workflow["jobs"].items() if "permissions" in job}
    assert writes == {"release"}
    release = workflow["jobs"]["release"]
    assert release["if"] == "startsWith(github.ref, 'refs/tags/v')"
    assert release["permissions"] == {
        "contents": "write", "attestations": "write", "id-token": "write",
    }
    assert not any("checkout" in step.get("uses", "") for step in release["steps"])


def test_workflow_builds_every_target_and_sums_them() -> None:
    workflow = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
    legs = {leg["target"]: leg["formats"] for leg in workflow["jobs"]["build"]["strategy"]["matrix"]["include"]}
    assert legs == {
        "x86_64-unknown-linux-gnu": "deb,appimage",
        "x86_64-pc-windows-msvc": "nsis",
        "aarch64-apple-darwin": "dmg",
        "x86_64-apple-darwin": "dmg",
    }
    run = "\n".join(step.get("run", "") for step in workflow["jobs"]["checksums"]["steps"])
    assert "scripts/check-sha256sums.py dist-desk --write" in run
    assert "sha256sum --check" in run


def test_linux_installers_are_built_on_an_older_system() -> None:
    workflow = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
    steps = {step.get("name", ""): step for step in workflow["jobs"]["build"]["steps"]}
    linux = steps["Build the Linux installers"]
    assert linux["if"] == "runner.os == 'Linux'"
    assert steps["Build the installers"]["if"] == "runner.os != 'Linux'"
    script = (ROOT / "scripts" / "build-linux-installers.sh").read_text(encoding="utf-8")
    assert re.search(r'^IMAGE="ubuntu@sha256:[0-9a-f]{64}"$', script, re.M)
    assert f"CARGO_PACKAGER_VERSION:-{build.PACKAGER_VERSION}" in script


def test_the_updater_looks_for_the_names_and_the_workflow_used_here() -> None:
    update = ROOT / "crates" / "update" / "src"
    names = (update / "release.rs").read_text(encoding="utf-8")
    for triple, fmt in (
        ("x86_64-unknown-linux-gnu", "appimage"),
        ("x86_64-unknown-linux-gnu", "deb"),
        ("x86_64-pc-windows-msvc", "nsis"),
        ("aarch64-apple-darwin", "dmg"),
        ("x86_64-apple-darwin", "dmg"),
    ):
        name = build.canonical_name("1.2.3", triple, fmt).removeprefix("FlintTrade-Desk-1.2.3-")
        assert f'"{name}"' in names
    text = WORKFLOW.read_text(encoding="utf-8")
    assert "FlintTrade-Desk-${VERSION}.sigstore.json" in text
    assert "FlintTrade-Desk-{version}.sigstore.json" in names
    updates = (update / "updates.rs").read_text(encoding="utf-8")
    assert f'".github/workflows/{WORKFLOW.name}"' in updates
    assert "repository: repository::ID," in updates


# --- trying a finished installer -------------------------------------------


def test_the_engine_must_be_beside_the_desk(tmp_path: Path) -> None:
    with pytest.raises(RuntimeError, match="found 0"):
        trial.programs(tmp_path)
    engine = tmp_path / "usr" / "bin" / "flinttrade-host"
    engine.parent.mkdir(parents=True)
    engine.write_bytes(b"")
    with pytest.raises(RuntimeError, match="not beside"):
        trial.programs(tmp_path)
    desk = engine.with_name("flinttrade-desk")
    desk.write_bytes(b"")
    with pytest.raises(RuntimeError, match="flinttrade-script is not beside"):
        trial.programs(tmp_path)
    engine.with_name("flinttrade-script").write_bytes(b"")
    assert trial.programs(tmp_path) == (desk, engine)


def test_a_folder_with_no_installer_fails(tmp_path: Path) -> None:
    assert trial.main([str(tmp_path)]) == 1


def test_every_leg_tries_its_installers_before_uploading_them() -> None:
    workflow = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
    steps = [step.get("name", "") for step in workflow["jobs"]["build"]["steps"]]
    tried = workflow["jobs"]["build"]["steps"][steps.index("Install each one and start its engine")]
    assert tried["run"] == "python scripts/try-desk-installer.py dist-desk"
    assert "if" not in tried and "continue-on-error" not in tried
    assert steps.index("Install each one and start its engine") < steps.index("Upload the installers")
    made = {suffix for _, suffix in build.FORMATS.values()}
    tried_kinds = {suffix for kinds in trial.INSTALL.values() for suffix in kinds}
    assert {Path(f"a{suffix}").suffix for suffix in made} == tried_kinds


# --- trying an update -----------------------------------------------------


def test_the_same_kinds_of_two_versions_are_tried(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(update.sys, "platform", "linux")
    older, newer = tmp_path / "older", tmp_path / "newer"
    for folder, version in ((older, "0.0.1"), (newer, "0.0.2")):
        folder.mkdir()
        for suffix in (".deb", ".AppImage"):
            (folder / f"FlintTrade-Desk-{version}-linux-x64{suffix}").write_bytes(b"")
    found = update.pairs(older, newer)
    assert [(update.version_of(a), update.version_of(b), a.suffix) for a, b in found] == [
        ("0.0.1", "0.0.2", ".deb"),
        ("0.0.1", "0.0.2", ".AppImage"),
    ]
    next(newer.glob("*.deb")).unlink()
    with pytest.raises(RuntimeError, match=r"one \.deb"):
        update.pairs(older, newer)


def test_every_kind_of_installer_is_updated_every_week() -> None:
    nightly = yaml.safe_load((WORKFLOW.parent / "weekly.yml").read_text(encoding="utf-8"))
    job = nightly["jobs"]["desk-updates"]
    tried = {kind for leg in job["strategy"]["matrix"]["include"] for kind in leg["formats"].split(",")}
    assert tried == set(build.FORMATS)
    made = {Path(f"a{suffix}").suffix for _, suffix in build.FORMATS.values()}
    assert made == {suffix for kinds in update.SUFFIXES.values() for suffix in kinds}
    released = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))["env"]["CARGO_PACKAGER_VERSION"]
    assert job["env"]["CARGO_PACKAGER_VERSION"] == released
    assert "continue-on-error" not in job
