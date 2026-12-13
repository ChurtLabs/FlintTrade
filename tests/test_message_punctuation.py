"""User-facing refusal and error strings use plain punctuation, no em dashes."""

from __future__ import annotations

import ast
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
PACKAGES = ROOT / "packages"

MODULES = [
    "core/core/src/flinttrade_core/order_routes.py",
    "core/core/src/flinttrade_core/smart_order_routes.py",
    "core/core/src/flinttrade_core/auth_routes.py",
    "core/core/src/flinttrade_core/auth_service.py",
    "core/core/src/flinttrade_core/agent_routes.py",
    "core/core/src/flinttrade_core/operations_routes.py",
    "core/core/src/flinttrade_core/auth_scopes.py",
    "core/data/src/flinttrade_data/sandbox_routes.py",
    "core/data/src/flinttrade_data/sandbox_engine.py",
    "services/engine/src/flinttrade_engine/mode_guard.py",
    "services/engine/src/flinttrade_engine/bracket_order.py",
    "services/engine/src/flinttrade_engine/smart_router.py",
]

LOG_METHODS = {"debug", "info", "warning", "warn", "error", "exception", "critical", "log"}
EM_DASH = "\u2014"


def _is_log_call(node: ast.AST) -> bool:
    if not (isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute)):
        return False
    if node.func.attr not in LOG_METHODS:
        return False
    target = node.func.value
    name = target.id if isinstance(target, ast.Name) else getattr(target, "attr", "")
    return "log" in name.lower()


def _docstring_ids(tree: ast.AST) -> set[int]:
    ids: set[int] = set()
    for node in ast.walk(tree):
        if isinstance(node, (ast.Module, ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef)):
            first = node.body[0] if node.body else None
            if isinstance(first, ast.Expr) and isinstance(first.value, ast.Constant):
                ids.add(id(first.value))
    return ids


def _message_em_dashes(path: Path) -> list[str]:
    tree = ast.parse(path.read_text(encoding="utf-8"))
    parents = {id(child): parent for parent in ast.walk(tree) for child in ast.iter_child_nodes(parent)}
    docstrings = _docstring_ids(tree)
    found: list[str] = []
    for node in ast.walk(tree):
        if not (isinstance(node, ast.Constant) and isinstance(node.value, str)):
            continue
        if EM_DASH not in node.value or id(node) in docstrings:
            continue
        current: ast.AST = node
        logged = False
        while id(current) in parents:
            current = parents[id(current)]
            if _is_log_call(current):
                logged = True
                break
            if isinstance(current, ast.stmt):
                break
        if not logged:
            found.append(f"{path.name}:{node.lineno}: {node.value[:60]!r}")
    return found


@pytest.mark.parametrize("module", MODULES)
def test_messages_use_plain_punctuation(module: str) -> None:
    assert _message_em_dashes(PACKAGES / module) == []

