"""flinttrade_native's Perpetual trainer and scorer (flinttrade_models::perpetual)."""

from __future__ import annotations

import hashlib
import json
import random

import pytest

from flinttrade_native import PERPETUAL_MAX_BUDGET, PERPETUAL_VERSION, PerpetualModel, perpetual_train

FEATURES = ["trend", "momentum", "noise"]
LABELS = ["SELL", "HOLD", "BUY"]


def _rows(count: int, seed: int) -> tuple[list[list[float]], list[int]]:
    rng = random.Random(seed)
    rows = [[rng.uniform(-1, 1) for _ in FEATURES] for _ in range(count)]
    classes = [2 if r[0] + 0.5 * r[1] > 0.4 else 0 if r[0] + 0.5 * r[1] < -0.4 else 1 for r in rows]
    return rows, classes


def _trained() -> tuple[str, str]:
    rows, classes = _rows(400, 3)
    return perpetual_train("signal_model", FEATURES, LABELS, rows, classes)


def test_training_gives_a_model_pinned_by_its_manifest() -> None:
    model_json, manifest_json = _trained()
    manifest = json.loads(manifest_json)
    assert manifest["kind"] == "perpetual"
    assert manifest["perpetual_version"] == PERPETUAL_VERSION
    assert manifest["model_sha256"] == hashlib.sha256(model_json.encode()).hexdigest()
    assert manifest["features"] == FEATURES and manifest["labels"] == LABELS
    assert manifest["training"] == {"budget": 0.5, "seed": 0}

    model = PerpetualModel(manifest_json, model_json.encode())
    assert (model.features, model.labels, model.name) == (FEATURES, LABELS, "signal_model")
    assert model.model_sha256 == manifest["model_sha256"]
    held_out, classes = _rows(200, 9)
    scores = model.score(held_out)
    assert all(abs(sum(row) - 1.0) < 1e-9 for row in scores)
    right = sum(max(range(3), key=row.__getitem__) == c for row, c in zip(scores, classes, strict=True))
    assert right / len(classes) > 0.8
    shares = model.feature_importance()
    assert abs(sum(shares) - 1.0) < 1e-9 and shares[0] > shares[2]


def test_changed_bytes_and_bad_manifests_are_refused() -> None:
    model_json, manifest_json = _trained()
    with pytest.raises(ValueError, match="SHA-256"):
        PerpetualModel(manifest_json, model_json.encode() + b" ")
    manifest = json.loads(manifest_json)
    with pytest.raises(ValueError, match="manifest"):
        PerpetualModel(json.dumps({**manifest, "extra": 1}), model_json.encode())
    with pytest.raises(ValueError, match="2 labels"):
        PerpetualModel(json.dumps({**manifest, "labels": ["DOWN", "UP"]}), model_json.encode())


def test_bad_rows_and_settings_are_refused() -> None:
    rows, classes = _rows(60, 1)
    model = PerpetualModel(*reversed(_trained_bytes()))
    with pytest.raises(ValueError, match="features"):
        model.score([[0.0, 0.0]])
    with pytest.raises(ValueError, match="finite"):
        model.score([[0.0, float("nan"), 0.0]])
    with pytest.raises(ValueError, match="budget"):
        perpetual_train("m", FEATURES, LABELS, rows, classes, budget=PERPETUAL_MAX_BUDGET * 2)
    with pytest.raises(ValueError, match="class 5"):
        perpetual_train("m", FEATURES, LABELS, rows, [5, *classes[1:]])
    with pytest.raises(ValueError, match="no training rows"):
        perpetual_train("m", FEATURES, LABELS, [], [])


def test_the_same_rows_train_the_same_text() -> None:
    assert _trained() == _trained()


def _trained_bytes() -> tuple[bytes, str]:
    model_json, manifest_json = _trained()
    return model_json.encode(), manifest_json
