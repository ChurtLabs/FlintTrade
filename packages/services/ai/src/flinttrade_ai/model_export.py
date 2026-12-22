"""Copies of saved tabular models, for the Rust side.

When FlintTrade saves or adopts a tabular model as a joblib file, it also
writes, in the same folder, a copy the Rust crate ``flinttrade-models`` reads
and the manifest that pins it:

* the signal model, trained with Perpetual: ``<name>.perpetual.json`` (the
  model's own JSON text, the same text the joblib file holds) and
  ``<name>.manifest.json`` (its features, labels, training budget and seed and
  the model text's SHA-256); see :func:`export_perpetual`
* the CatBoost stock advisor and the scikit-learn regime forest:
  ``<name>.onnx`` (the model converted to ONNX) and ``<name>.manifest.json``
  (feature names and order, the input's type, the class labels and the ONNX
  file's SHA-256)

Either way the manifest is the copy's integrity sidecar. ``<name>`` is the
joblib file's name without its suffix, so ``signal_model.joblib`` sits beside
``signal_model.perpetual.json`` and ``signal_model.manifest.json``.

The ONNX conversion follows ``scripts/record_models_vectors/tabular.py``, the
recorder of the Rust crate's golden vectors: ONNX opset 15, ``ai.onnx.ml``
opset 3 for scikit-learn, no ZipMap, one float32 input named ``features``.

Before an ONNX copy is written the export scores a set of rows with both the
fitted model and the ONNX graph (through ``onnx.reference``, the pure-Python
evaluator that ships with ``onnx``) and refuses to write when any probability
differs by more than :data:`MAX_PROBABILITY_GAP`. The rows are the model's
own evaluation rows when the trainer kept them, plus a fixed sample built
from the split points of the model's own trees, rounded to float32 because
the ONNX tree operators read float32. A Perpetual copy needs no such check:
it is the model's own text, and it is loaded back in Rust under the manifest
before it is written.

An export never raises: it returns an :class:`OnnxExport` or a
:class:`ModelCopy` that says what was written or why nothing was, and removes
any copy and manifest left from an earlier model of the same name, so the
Rust side never scores a model that no longer matches the joblib file beside
it.
"""

from __future__ import annotations

import hashlib
import json
import logging
import os
import tempfile
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from importlib import metadata
from pathlib import Path
from typing import Any, Literal

logger = logging.getLogger("flinttrade.ai.model_export")

ModelKind = Literal["catboost", "random_forest"]

#: The ONNX opsets the exports target, the same as the recorder's.
ONNX_OPSET = 15
ML_OPSET = 3
#: The manifest schema ``flinttrade-models`` reads for an ONNX copy.
MANIFEST_SCHEMA = 1
#: The manifest schema ``flinttrade-models`` reads for a Perpetual copy.
PERPETUAL_MANIFEST_SCHEMA = 1
#: The suffix of a Perpetual model copy.
PERPETUAL_SUFFIX = ".perpetual.json"
#: The largest probability gap allowed between the fitted model and its ONNX copy.
MAX_PROBABILITY_GAP = 1e-5
#: Rows of the fixed sample built from the trees' split points.
SAMPLE_ROWS = 64
#: Most of the model's own evaluation rows that are checked.
OWN_ROWS = 64
#: Name of the graph input, as in the recorder.
INPUT_NAME = "features"

_EXPORT_PACKAGES = ("onnx", "onnxmltools", "skl2onnx")


@dataclass(frozen=True)
class OnnxExport:
    """What an export did."""

    written: bool
    onnx_path: Path
    manifest_path: Path
    reason: str = ""
    rows_checked: int = 0
    max_gap: float | None = None


class ExportRefused(RuntimeError):
    """The ONNX copy would not score like the fitted model, or cannot be made."""


def onnx_paths(joblib_path: Path | str) -> tuple[Path, Path]:
    """The ONNX copy's and the manifest's paths for a saved model."""
    path = Path(joblib_path)
    stem = path.name[: -len(path.suffix)] if path.suffix else path.name
    return path.with_name(f"{stem}.onnx"), path.with_name(f"{stem}.manifest.json")


def perpetual_path(joblib_path: Path | str) -> Path:
    """The Perpetual copy's path for a saved model; the manifest's is :func:`onnx_paths`' second."""
    onnx_path, _manifest_path = onnx_paths(joblib_path)
    return onnx_path.with_name(onnx_path.name[: -len(".onnx")] + PERPETUAL_SUFFIX)


@dataclass(frozen=True)
class ModelCopy:
    """What a Perpetual export did."""

    written: bool
    model_path: Path
    manifest_path: Path
    reason: str = ""


def export_perpetual(classifier: Any, joblib_path: Path | str) -> ModelCopy:
    """Write the Perpetual copy and its manifest beside the model saved at ``joblib_path``.

    ``classifier`` is a :class:`flinttrade_ai.perpetual_model.PerpetualClassifier`.
    The manifest takes the saved file's name; the digest it pins is the model
    text's own, so renaming changes no pin. The pair is loaded back in Rust
    before anything is written.
    """
    model_path = perpetual_path(joblib_path)
    onnx_path, manifest_path = onnx_paths(joblib_path)
    name = manifest_path.name[: -len(".manifest.json")]
    try:
        from flinttrade_ai.perpetual_model import PerpetualClassifier

        if not isinstance(classifier, PerpetualClassifier):
            raise ExportRefused("only a Perpetual classifier has a Perpetual copy")
        manifest = classifier.manifest
        manifest["name"] = name
        manifest_bytes = (json.dumps(manifest, indent=2) + "\n").encode("utf-8")
        model_bytes = classifier.model_json.encode("utf-8")
        # The pair as it will be written must load in Rust, digest and all.
        PerpetualClassifier(classifier.model_json, manifest_bytes.decode("utf-8"))
        # Take the old manifest away before the new model lands, so no reader
        # pairs an old manifest with a new model; then publish both, model first.
        manifest_path.unlink(missing_ok=True)
        onnx_path.unlink(missing_ok=True)
        _atomic_write(model_path, model_bytes)
        _atomic_write(manifest_path, manifest_bytes)
    except Exception as error:  # noqa: BLE001 - an export must never break a save
        reason = str(error) if isinstance(error, ExportRefused) else f"{type(error).__name__}: {error}"
        remove_model_copy(joblib_path)
        logger.warning("No Perpetual copy of %s: %s", Path(joblib_path).name, reason)
        return ModelCopy(False, model_path, manifest_path, reason=reason)
    logger.info("Wrote the Perpetual copy of %s", Path(joblib_path).name)
    return ModelCopy(True, model_path, manifest_path)


def export_catboost(
    model: Any,
    joblib_path: Path | str,
    *,
    features: Sequence[str],
    labels: Sequence[str],
    check_rows: Sequence[Sequence[float]] | None = None,
) -> OnnxExport:
    """Write the ONNX copy of a fitted CatBoost classifier (the stock advisor)."""

    def convert(_width: int) -> Any:
        import onnx

        with tempfile.TemporaryDirectory() as tmp:
            onnx_file = Path(tmp) / "model.onnx"
            model.save_model(str(onnx_file), format="onnx")
            return onnx.load(str(onnx_file))

    def score(rows: Any) -> Any:
        return model.predict_proba(rows)

    return _export("catboost", joblib_path, convert, score, features, labels, check_rows)


def export_random_forest(
    model: Any,
    joblib_path: Path | str,
    *,
    features: Sequence[str],
    labels: Sequence[str],
    check_rows: Sequence[Sequence[float]] | None = None,
) -> OnnxExport:
    """Write the ONNX copy of a fitted scikit-learn random forest classifier."""

    def convert(width: int) -> Any:
        from skl2onnx import convert_sklearn
        from skl2onnx.common.data_types import FloatTensorType

        return convert_sklearn(
            model,
            initial_types=[(INPUT_NAME, FloatTensorType([None, width]))],
            options={id(model): {"zipmap": False}},
            target_opset={"": ONNX_OPSET, "ai.onnx.ml": ML_OPSET},
        )

    def score(rows: Any) -> Any:
        return model.predict_proba(rows)

    return _export("random_forest", joblib_path, convert, score, features, labels, check_rows)


def remove_model_copy(joblib_path: Path | str) -> None:
    """Remove every copy and the manifest of a saved model, the manifest first."""
    onnx_path, manifest_path = onnx_paths(joblib_path)
    for path in (manifest_path, onnx_path, perpetual_path(joblib_path)):
        try:
            path.unlink(missing_ok=True)
        except OSError:
            logger.warning("Could not remove the stale %s", path, exc_info=True)


def _export(
    kind: ModelKind,
    joblib_path: Path | str,
    convert: Callable[[int], Any],
    score: Callable[[Any], Any],
    features: Sequence[str],
    labels: Sequence[str],
    check_rows: Sequence[Sequence[float]] | None,
) -> OnnxExport:
    onnx_path, manifest_path = onnx_paths(joblib_path)
    name = manifest_path.name[: -len(".manifest.json")]
    try:
        missing = [package for package in _EXPORT_PACKAGES if not _installed(package)]
        if missing:
            raise ExportRefused(
                f"the ONNX export packages are not installed ({', '.join(missing)}); "
                "install flinttrade-ai with the ml extra"
            )
        model_bytes, output, rows_checked, max_gap = _build(
            kind, name, convert, score, list(features), list(labels), check_rows
        )
        manifest = {
            "schema": MANIFEST_SCHEMA,
            "name": name,
            "kind": kind,
            "onnx_sha256": hashlib.sha256(model_bytes).hexdigest(),
            "input": {"name": INPUT_NAME, "dtype": "float32", "features": list(features)},
            "output": {"probabilities": output, "labels": list(labels)},
        }
        manifest_bytes = (json.dumps(manifest, indent=2) + "\n").encode("utf-8")
        # Take the old manifest away before the new ONNX file lands, so no reader
        # pairs an old manifest with a new model; then publish both, model first.
        manifest_path.unlink(missing_ok=True)
        perpetual_path(joblib_path).unlink(missing_ok=True)
        _atomic_write(onnx_path, model_bytes)
        _atomic_write(manifest_path, manifest_bytes)
    except Exception as error:  # noqa: BLE001 - an export must never break a save
        reason = str(error) if isinstance(error, ExportRefused) else f"{type(error).__name__}: {error}"
        remove_model_copy(joblib_path)
        logger.warning("No ONNX copy of %s: %s", Path(joblib_path).name, reason)
        return OnnxExport(False, onnx_path, manifest_path, reason=reason)
    logger.info(
        "Wrote the ONNX copy of %s (%d rows checked, largest gap %.3g)",
        Path(joblib_path).name,
        rows_checked,
        max_gap,
    )
    return OnnxExport(True, onnx_path, manifest_path, rows_checked=rows_checked, max_gap=max_gap)


def _build(
    kind: ModelKind,
    name: str,
    convert: Callable[[int], Any],
    score: Callable[[Any], Any],
    features: list[str],
    labels: list[str],
    check_rows: Sequence[Sequence[float]] | None,
) -> tuple[bytes, str, int, float]:
    import numpy as np
    import onnx

    if not features or len(set(features)) != len(features) or not all(features):
        raise ExportRefused("the feature names are empty or repeated")
    if not labels or len(set(labels)) != len(labels) or not all(labels):
        raise ExportRefused("the class labels are empty or repeated")

    model = _strip_zipmap(convert(len(features)))
    if not model.graph.input or model.graph.input[0].name != INPUT_NAME:
        raise ExportRefused(f"the ONNX graph's input is not named {INPUT_NAME!r}")
    output = _probability_output(model)

    rows = _check_rows(model, len(features), check_rows)
    expected = np.asarray(score(rows.astype(np.float64)), dtype=np.float64)
    if expected.shape != (len(rows), len(labels)):
        raise ExportRefused(
            f"the fitted model gives probabilities of shape {expected.shape}, expected {(len(rows), len(labels))}"
        )

    _stamp(model, name, kind)
    onnx.checker.check_model(model)
    # Score the bytes that will be written, not the in-memory graph.
    candidate = onnx.load_from_string(model.SerializeToString(deterministic=True))
    got = _reference_scores(candidate, output, rows)
    if got.shape != expected.shape:
        raise ExportRefused(f"the ONNX copy gives probabilities of shape {got.shape}, expected {expected.shape}")
    gaps = np.abs(got - expected)
    max_gap = float(np.max(gaps)) if gaps.size else 0.0
    if not np.all(np.isfinite(got)) or max_gap > MAX_PROBABILITY_GAP:
        raise ExportRefused(
            f"the ONNX copy disagrees with the fitted model by {max_gap:.3g} "
            f"(the limit is {MAX_PROBABILITY_GAP:g}) on {len(rows)} rows"
        )

    model.metadata_props.add(key="flinttrade.rows_checked", value=str(len(rows)))
    model.metadata_props.add(key="flinttrade.max_probability_gap", value=f"{max_gap:.3g}")
    onnx.checker.check_model(model)
    return model.SerializeToString(deterministic=True), output, len(rows), max_gap


def _stamp(model: Any, name: str, kind: ModelKind) -> None:
    """Make the graph reproducible and record what produced it.

    The manifest takes no fields beyond the ones ``flinttrade-models`` reads,
    so the producing versions go in the ONNX file's own metadata.
    """
    import onnx

    model.producer_name = "flinttrade"
    model.producer_version = _version("flinttrade-ai")
    model.doc_string = ""
    model.graph.name = name
    del model.metadata_props[:]
    model.metadata_props.add(key="flinttrade.kind", value=kind)
    for package in ("onnx", "onnxmltools", "skl2onnx", _trainer_package(kind)):
        model.metadata_props.add(key=f"flinttrade.exporter.{package}", value=_version(package))
    seen: dict[str, int] = {}
    for opset in model.opset_import:
        seen[opset.domain] = max(seen.get(opset.domain, 0), opset.version)
    del model.opset_import[:]
    for domain, version in sorted(seen.items()):
        model.opset_import.append(onnx.helper.make_opsetid(domain, version))


def _trainer_package(kind: ModelKind) -> str:
    return {"catboost": "catboost", "random_forest": "scikit-learn"}[kind]


def _strip_zipmap(model: Any) -> Any:
    """Expose ZipMap's input tensor as the probabilities output, as the recorder does."""
    import onnx

    graph = model.graph
    for node in list(graph.node):
        if node.op_type != "ZipMap":
            continue
        tensor_name = node.input[0]
        zipped_name = node.output[0]
        graph.node.remove(node)
        for output in list(graph.output):
            if output.name == zipped_name:
                graph.output.remove(output)
        graph.output.append(onnx.helper.make_tensor_value_info(tensor_name, onnx.TensorProto.FLOAT, [None, None]))
    return model


def _probability_output(model: Any) -> str:
    """The name of the graph's float probability output."""
    import onnx

    for output in model.graph.output:
        if output.type.tensor_type.elem_type == onnx.TensorProto.FLOAT:
            return str(output.name)
    raise ExportRefused("the ONNX graph has no float probability output")


def _check_rows(model: Any, width: int, own_rows: Sequence[Sequence[float]] | None) -> Any:
    """The model's own rows (at most :data:`OWN_ROWS`) and the fixed sample, as float32."""
    import numpy as np

    sample = _split_point_sample(model, width)
    if own_rows is None or len(own_rows) == 0:
        return sample
    own = np.asarray(list(own_rows)[-OWN_ROWS:], dtype=np.float64)
    if own.ndim != 2 or own.shape[1] != width:
        raise ExportRefused(f"the evaluation rows have shape {own.shape}; the model reads {width} features")
    own = own.astype(np.float32)
    own = own[np.all(np.isfinite(own), axis=1)]
    return np.concatenate([own, sample])


def _split_point_sample(model: Any, width: int) -> Any:
    """Seeded rows between (and beyond) the trees' own split points.

    Each feature takes values half-way between two neighbouring split
    points, or just outside the outermost ones, so the rows reach many
    leaves and never sit on a split point, where float32 and float64
    comparisons can differ.
    """
    import numpy as np
    from onnx import helper

    splits: list[set[float]] = [set() for _ in range(width)]
    for node in model.graph.node:
        if not node.op_type.startswith("TreeEnsemble"):
            continue
        attributes = {attribute.name: helper.get_attribute_value(attribute) for attribute in node.attribute}
        feature_ids = attributes.get("nodes_featureids") or []
        values = attributes.get("nodes_values") or []
        modes = attributes.get("nodes_modes") or []
        for index, (feature, value) in enumerate(zip(feature_ids, values, strict=False)):
            mode = modes[index] if index < len(modes) else b"BRANCH_LEQ"
            if mode in (b"LEAF", "LEAF") or not 0 <= int(feature) < width:
                continue
            if np.isfinite(value):
                splits[int(feature)].add(float(np.float32(value)))

    rng = np.random.default_rng(0)
    rows = np.zeros((SAMPLE_ROWS, width), dtype=np.float32)
    for column, points in enumerate(splits):
        if not points:
            rows[:, column] = np.float32(rng.normal(0.0, 1.0))
            continue
        ordered = sorted(points)
        candidates = [ordered[0] - 1.0 - abs(ordered[0]) * 0.01]
        candidates += [(low + high) / 2.0 for low, high in zip(ordered, ordered[1:], strict=False)]
        candidates.append(ordered[-1] + 1.0 + abs(ordered[-1]) * 0.01)
        picks = rng.integers(0, len(candidates), size=SAMPLE_ROWS)
        rows[:, column] = np.asarray([candidates[pick] for pick in picks], dtype=np.float32)
    return rows


def _reference_scores(model: Any, output: str, rows: Any) -> Any:
    """Score rows with the ONNX graph through ``onnx.reference``."""
    import numpy as np
    from onnx.reference import ReferenceEvaluator

    evaluator = ReferenceEvaluator(model)
    (result,) = evaluator.run([output], {INPUT_NAME: np.asarray(rows, dtype=np.float32)})
    return np.asarray(result, dtype=np.float64)


def _atomic_write(path: Path, data: bytes) -> None:
    """Write a file through a temporary file in the same folder and a rename."""
    path.parent.mkdir(parents=True, exist_ok=True)
    descriptor, name = tempfile.mkstemp(prefix=f".{path.name}.", suffix=".tmp", dir=path.parent)
    temporary = Path(name)
    try:
        with os.fdopen(descriptor, "wb") as handle:
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)


def _installed(package: str) -> bool:
    try:
        metadata.version(package)
    except metadata.PackageNotFoundError:
        return False
    return True


def _version(package: str) -> str:
    try:
        return metadata.version(package)
    except metadata.PackageNotFoundError:
        return "unknown"
