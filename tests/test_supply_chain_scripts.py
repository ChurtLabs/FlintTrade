"""Supply-chain helper script behaviour tests."""

from __future__ import annotations

import importlib.util
import subprocess
import sys
import tomllib
from pathlib import Path
from types import ModuleType


ROOT = Path(__file__).resolve().parents[1]


def test_generate_sbom_help_does_not_write_default_file(tmp_path: Path) -> None:
    result = subprocess.run(
        [sys.executable, str(ROOT / "scripts" / "generate-sbom.py"), "--help"],
        cwd=tmp_path,
        text=True,
        capture_output=True,
        check=False,
    )

    assert result.returncode == 0
    assert "--output" in result.stdout
    assert not (tmp_path / "sbom.json").exists()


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

