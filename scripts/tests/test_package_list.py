"""The package list that goes with a release: scripts/generate-sbom.py."""

from __future__ import annotations

import importlib.util
import tomllib
from pathlib import Path
from types import ModuleType


ROOT = Path(__file__).resolve().parents[2]


def _sbom() -> ModuleType:
    spec = importlib.util.spec_from_file_location("generate_sbom", ROOT / "scripts" / "generate-sbom.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_the_sbom_lists_what_is_compiled_in_and_nothing_else() -> None:
    sbom = _sbom()

    def package(name: str, source: str | None, program: str = "") -> dict:
        targets = [{"name": program or name, "kind": ["bin"] if program else ["lib"]}]
        return {"id": name, "name": name, "version": "1.2.3", "license": "MIT/Apache-2.0", "source": source, "targets": targets}

    def uses(name: str, *dependencies: tuple[str, str | None]) -> dict:
        return {"id": name, "deps": [{"pkg": other, "dep_kinds": [{"kind": kind}]} for other, kind in dependencies]}

    metadata = {
        "packages": [
            package("host", None, "flinttrade-host"),
            package("ours", None),
            *(package(name, "registry+index") for name in ("direct", "deeper", "builds", "tests", "unrelated")),
        ],
        "resolve": {
            "nodes": [
                uses("host", ("ours", None), ("builds", "build"), ("tests", "dev")),
                uses("ours", ("direct", None)),
                uses("direct", ("deeper", None)),
                *(uses(name) for name in ("deeper", "builds", "tests", "unrelated")),
            ]
        },
    }
    found = sorted(sbom.compiled_in(metadata, "flinttrade-host"), key=lambda entry: entry["name"])
    assert [entry["name"] for entry in found] == ["deeper", "direct"]
    lock = '[[package]]\nname = "direct"\nversion = "1.2.3"\nchecksum = "ab"\n'
    assert sbom.component(found[1], sbom.checksums(lock)) == {
        "type": "library",
        "bom-ref": "pkg:cargo/direct@1.2.3",
        "name": "direct",
        "version": "1.2.3",
        "purl": "pkg:cargo/direct@1.2.3",
        "licenses": [{"expression": "MIT OR Apache-2.0"}],
        "hashes": [{"alg": "SHA-256", "content": "ab"}],
    }


def test_the_sbom_covers_every_program_in_the_installers_and_goes_with_them() -> None:
    config = tomllib.loads((ROOT / "apps/desk/packaging/installers.toml").read_text(encoding="utf-8"))
    assert {binary["path"] for binary in config["binaries"]} == set(_sbom().PROGRAMS)
    workflow = (ROOT / ".github/workflows/desk-installers.yml").read_text(encoding="utf-8")
    written = 'python3 scripts/generate-sbom.py --output "dist-desk/FlintTrade-Desk-${VERSION}-packages.cdx.json"'
    assert workflow.index(written) < workflow.index("check-sha256sums.py dist-desk --write")



def test_a_licence_many_packages_share_is_written_once(tmp_path: Path) -> None:
    spec = importlib.util.spec_from_file_location("licences", ROOT / "scripts" / "third_party_licences.py")
    assert spec is not None and spec.loader is not None
    licences = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(licences)
    packages = []
    for name in ("one", "two"):
        (tmp_path / name).mkdir()
        (tmp_path / name / "LICENSE-MIT").write_text("The same words", encoding="utf-8")
        packages.append({"name": name, "version": "1.0.0", "license": "MIT", "repository": None,
                         "manifest_path": str(tmp_path / name / "Cargo.toml")})
    written = licences.render(packages)
    assert written.count("The same words") == 1
    assert "one 1.0.0, two 1.0.0\n" in written
