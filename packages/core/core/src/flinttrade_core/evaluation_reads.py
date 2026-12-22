"""Small, read-only views for the desk's Evaluation window.

Every function here reads; none writes a store, a file or a model. The routes
in :mod:`flinttrade_core.backtest_routes` authorise each record with the same
checks as the single-record reads before any of it is shown.
"""
from __future__ import annotations

import hashlib
import json
import math
import time
from collections.abc import Iterable, Mapping
from datetime import UTC, datetime
from decimal import Decimal, InvalidOperation
from pathlib import Path
from typing import Any

from .market_timezone import IST

DEFAULT_LIMIT = 20
MAX_LIMIT = 100
#: The largest manifest file that is read; a real one is a few hundred bytes.
MAX_MANIFEST_BYTES = 1 << 20
#: The model kinds ``flinttrade_ai.model_export`` writes an ONNX copy of.
MODEL_KINDS = frozenset({"catboost", "random_forest"})
#: The kind of a Perpetual copy's manifest (the signal model).
PERPETUAL_KIND = "perpetual"
#: Every key of a Perpetual copy's manifest, and nothing else.
PERPETUAL_KEYS = frozenset({
    "schema", "name", "kind", "perpetual_version", "model_sha256", "features", "labels", "training",
})


def page_args(args: Mapping[str, str]) -> tuple[int, int]:
    """``limit`` (default 20, at most 100) and ``offset`` (default 0) from a query.

    Raises:
        ValueError: With a fixed public message when either is not an integer.
    """
    try:
        limit = int(args.get("limit", DEFAULT_LIMIT))
    except (TypeError, ValueError):
        raise ValueError("limit must be an integer") from None
    try:
        offset = int(args.get("offset", 0))
    except (TypeError, ValueError):
        raise ValueError("offset must be an integer") from None
    return max(1, min(MAX_LIMIT, limit)), max(0, offset)


def page(items: list[Any], limit: int, offset: int) -> tuple[list[Any], dict[str, int]]:
    """One page of ``items`` and the paging fields that go beside it."""
    return items[offset: offset + limit], {"total": len(items), "limit": limit, "offset": offset}


def ist(moment: datetime) -> str:
    """ISO-8601 in India Standard Time with an explicit ``+05:30``; a naive time is read as UTC."""
    if moment.tzinfo is None:
        moment = moment.replace(tzinfo=UTC)
    return moment.astimezone(IST).isoformat()


def money(value: Any) -> str | None:
    """A finite amount as a plain decimal string, else ``None``."""
    if isinstance(value, bool) or not isinstance(value, (int, float, str, Decimal)):
        return None
    try:
        amount = Decimal(str(value))
    except (InvalidOperation, ValueError):
        return None
    return format(amount, "f") if amount.is_finite() else None


def _text(value: Any) -> str | None:
    return value if isinstance(value, str) and value else None


def experiment_summary(record: Mapping[str, Any], latest: Mapping[str, Any] | None) -> dict[str, Any]:
    """A small summary of one experiment and its newest trial's status."""
    manifest = record["manifest"]
    strategy, model = manifest.get("strategy"), manifest.get("model")
    data = manifest.get("data") if isinstance(manifest.get("data"), dict) else {}
    config = manifest.get("config") if isinstance(manifest.get("config"), dict) else {}
    scope = manifest.get("control_scope") if isinstance(manifest.get("control_scope"), dict) else {}
    return {
        "id": record["id"],
        "producer": _text(manifest.get("producer")),
        "role": _text(manifest.get("role")),
        "strategy": _text(strategy.get("name")) if isinstance(strategy, dict) else _text(strategy),
        "model": _text(model.get("model")) if isinstance(model, dict) else _text(model),
        "run_id": _text(scope.get("run_id")),
        "symbol": _text(config.get("symbol")),
        "exchange": _text(config.get("exchange")),
        "interval": _text(config.get("interval")),
        "start_date": _text(config.get("start_date")),
        "end_date": _text(config.get("end_date")),
        "initial_capital": money(config.get("initial_capital")),
        "data_source": _text(data.get("source")),
        "data_manifest_id": _text(data.get("manifest_id")),
        "provenance_status": _text(data.get("provenance_status")),
        "trial_count": len(record["trials"]),
        "latest_trial": None if latest is None else {"id": latest["id"], "status": latest["status"]},
    }


def may_read_experiment(manifest: Mapping[str, Any], actor: str) -> bool:
    """A cheap test that is *necessary* for the single-record read to pass.

    It only skips records that read would refuse anyway; the route still runs
    that read's own check on every record this lets through.
    """
    scope = manifest.get("control_scope")
    if scope is not None:
        return isinstance(scope, dict) and scope.get("actor") == actor
    data = manifest.get("data")
    return isinstance(data, dict) and isinstance(data.get("scope"), dict) and bool(data["scope"])


def adoption_summary(record: Mapping[str, Any]) -> dict[str, Any]:
    """A small summary of one adoption: its request, outcome and last phase."""
    request = record.get("request") if isinstance(record.get("request"), dict) else {}
    reason = record.get("reason")
    return {
        "id": record["id"],
        "run_id": _text(request.get("run_id")),
        "role": _text(request.get("role")),
        "candidate": _text(request.get("candidate")),
        "kind": _text(request.get("kind")),
        "expected_generation": request.get("expected_generation")
        if type(request.get("expected_generation")) is int else None,
        "status": _text(record.get("status")),
        "phase": _text(record.get("phase")),
        "reason": reason[:240] if isinstance(reason, str) and reason else None,
    }


def retraining_record(result: Any) -> dict[str, Any]:
    """One signal-model retraining attempt with its time in IST."""
    record = result.to_dict()
    record["timestamp"] = ist(result.timestamp)
    return record


def model_folders(config: Mapping[str, Any]) -> list[Path]:
    """The folders that hold saved tabular models, without creating any."""
    folders: list[Path] = []
    pipeline = config.get("ML_SIGNAL_PIPELINE")
    model_path = getattr(pipeline, "model_path", None)
    if isinstance(model_path, (str, Path)) and str(model_path):
        folders.append(Path(model_path).parent)
    retrain = config.get("ML_SIGNAL_RETRAIN_CONFIG")
    model_dir = getattr(retrain, "model_dir", None)
    if isinstance(model_dir, (str, Path)) and str(model_dir):
        folders.append(Path(model_dir))
    workspace = config.get("WORKSPACE_DIR")
    if isinstance(workspace, (str, Path)) and str(workspace):
        folders.append(Path(workspace) / "models")
    unique: list[Path] = []
    for folder in folders:
        resolved = folder.absolute()
        if resolved not in unique and resolved.is_dir() and not resolved.is_symlink():
            unique.append(resolved)
    return unique


def saved_models(folders: Iterable[Path]) -> list[Path]:
    """Saved joblib models and retrained signal bundles, by name; temporary copies are skipped."""
    found: list[Path] = []
    for folder in folders:
        for path in folder.iterdir():
            name = path.name
            if (name.startswith(".") or ".candidate." in name or path.is_symlink() or not path.is_file()
                    or not (name.endswith(".joblib") or (name.startswith("signal_model_") and name.endswith(".bundle")))):
                continue
            found.append(path)
    return sorted(found, key=lambda path: (path.name, str(path.parent)))


def _regular(path: Path) -> bool:
    return path.is_file() and not path.is_symlink()


def _sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _names(value: Any) -> bool:
    return (isinstance(value, list) and bool(value) and all(isinstance(item, str) and item for item in value)
            and len(set(value)) == len(value))


def _sha256_text(value: Any) -> bool:
    return isinstance(value, str) and len(value) == 64 and all(c in "0123456789abcdef" for c in value)


def _perpetual_problem(manifest: dict[str, Any], stem: str, model_path: Path) -> str | None:
    """The first way a Perpetual copy's manifest fails ``flinttrade-models``' checks, or ``None``.

    The budget and digest checks are the Rust side's own; the model itself is
    not parsed here.
    """
    from flinttrade_ai.model_export import PERPETUAL_MANIFEST_SCHEMA
    from flinttrade_ai.perpetual_model import MAX_BUDGET

    if set(manifest) != PERPETUAL_KEYS or manifest.get("schema") != PERPETUAL_MANIFEST_SCHEMA:
        return "schema"
    if manifest.get("name") != stem:
        return "name"
    if not _names(manifest.get("features")):
        return "input"
    labels = manifest.get("labels")
    if not _names(labels) or len(labels) < 2:
        return "output"
    training, version = manifest.get("training"), manifest.get("perpetual_version")
    budget = training.get("budget") if isinstance(training, dict) else None
    seed = training.get("seed") if isinstance(training, dict) else None
    if (not isinstance(version, str) or not version or not isinstance(training, dict) or set(training) != {"budget", "seed"}
            or isinstance(budget, bool) or not isinstance(budget, (int, float)) or not math.isfinite(budget)
            or not 0 < budget <= MAX_BUDGET or type(seed) is not int or seed < 0):
        return "training"
    if not _sha256_text(manifest.get("model_sha256")):
        return "model_sha256"
    if not _regular(model_path):
        return "model_missing"
    if _sha256(model_path) != manifest["model_sha256"]:
        return "model_sha256_mismatch"
    return None


def _manifest_problem(manifest: Any, stem: str, onnx_path: Path, model_path: Path) -> str | None:
    """The first way the manifest fails ``flinttrade_ai.model_export``'s contract, or ``None``."""
    from flinttrade_ai.model_export import INPUT_NAME, MANIFEST_SCHEMA

    if isinstance(manifest, dict) and manifest.get("kind") == PERPETUAL_KIND:
        return _perpetual_problem(manifest, stem, model_path)
    if not isinstance(manifest, dict) or manifest.get("schema") != MANIFEST_SCHEMA:
        return "schema"
    if manifest.get("name") != stem:
        return "name"
    if manifest.get("kind") not in MODEL_KINDS:
        return "kind"
    model_input, output = manifest.get("input"), manifest.get("output")
    if (not isinstance(model_input, dict) or model_input.get("name") != INPUT_NAME
            or model_input.get("dtype") != "float32" or not _names(model_input.get("features"))):
        return "input"
    if (not isinstance(output, dict) or not isinstance(output.get("probabilities"), str)
            or not output["probabilities"] or not _names(output.get("labels"))):
        return "output"
    expected = manifest.get("onnx_sha256")
    if not _sha256_text(expected):
        return "onnx_sha256"
    if not _regular(onnx_path):
        return "onnx_missing"
    if _sha256(onnx_path) != expected:
        return "onnx_sha256_mismatch"
    return None


def model_file_check(path: Path) -> dict[str, Any] | None:
    """Whether a saved model's copy (ONNX or Perpetual) and manifest exist and the manifest checks out.

    ``copy`` names the copy beside the model: ``perpetual`` (the signal
    model's own text), ``onnx`` (an exported advisor or forest), or ``None``.
    ``None`` when the model file went away while it was being read.
    """
    from flinttrade_ai.model_export import onnx_paths, perpetual_path

    try:
        modified = path.stat().st_mtime
    except OSError:
        return None
    onnx_path, manifest_path = onnx_paths(path)
    model_path = perpetual_path(path)
    stem = manifest_path.name[: -len(".manifest.json")]
    has_onnx, has_manifest = _regular(onnx_path), _regular(manifest_path)
    copy = "perpetual" if _regular(model_path) else "onnx" if has_onnx else None
    result: dict[str, Any] = {
        "name": path.name,
        "kind": "bundle" if path.name.endswith(".bundle") else "joblib",
        "modified_at": ist(datetime.fromtimestamp(modified, tz=UTC)),
        "onnx": has_onnx,
        "copy": copy,
        "manifest": has_manifest,
        "manifest_check": "missing",
        "reason": None,
        "model_kind": None,
        "feature_count": None,
        "labels": None,
    }
    if not has_manifest:
        return result
    try:
        if manifest_path.stat().st_size > MAX_MANIFEST_BYTES:
            problem, manifest = "too_large", None
        else:
            manifest = json.loads(manifest_path.read_bytes().decode("utf-8"))
            problem = _manifest_problem(manifest, stem, onnx_path, model_path)
    except OSError:
        problem, manifest = "unreadable", None
    except (UnicodeDecodeError, ValueError):
        problem, manifest = "not_json", None
    if problem is not None:
        result.update(manifest_check="invalid", reason=problem)
        return result
    if manifest["kind"] == PERPETUAL_KIND:
        features, labels = manifest["features"], manifest["labels"]
    else:
        features, labels = manifest["input"]["features"], manifest["output"]["labels"]
    result.update(manifest_check="ok", model_kind=manifest["kind"], feature_count=len(features), labels=list(labels))
    return result


def live_qualification_snapshot(owner: Any) -> dict[str, Any]:
    """What the Live qualification owner holds now, read under its lock.

    This never calls ``qualifies()``: that check retires stale evidence, which
    is a write. Whether the gate admits Live right now is the ping's
    ``decision_model_live_qualified``.
    """
    with owner._lock:
        record, expires = owner._record, owner._expires
        cases, max_age = owner._cases, owner._max_age
    remaining = expires - time.monotonic() if record is not None else None
    held = None
    if isinstance(record, dict):
        held = {key: record.get(key) if isinstance(record.get(key), str) else None
                for key in ("model_revision", "policy_revision", "source_revision", "config_revision")}
        held["qualified"] = record.get("qualified") is True
        case_ids = record.get("case_ids")
        held["case_count"] = len(case_ids) if isinstance(case_ids, list) else None
    expired = None if remaining is None else remaining <= 0
    expires_at = None
    if remaining is not None and not expired and math.isfinite(remaining):
        expires_at = ist(datetime.fromtimestamp(time.time() + remaining, tz=UTC))
    return {
        "configured": bool(cases),
        "case_count": len(cases),
        "max_age_seconds": max_age if cases else None,
        "record": held,
        "expired": expired,
        "expires_at": expires_at,
    }
