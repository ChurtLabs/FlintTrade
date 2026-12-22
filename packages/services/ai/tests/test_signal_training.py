"""SignalGenerator trains for real with Perpetual, in Rust."""

from __future__ import annotations

import hashlib
import pickle
import random
import sys
from pathlib import Path
from typing import Any

import pytest

from flinttrade_ai.perpetual_model import PerpetualClassifier
from flinttrade_ai.signals import SignalGenerator


def _random_walk_bars(count: int, seed: int = 7) -> list[dict[str, Any]]:
    rng = random.Random(seed)
    price = 100.0
    bars: list[dict[str, Any]] = []
    for index in range(count):
        price *= 1 + rng.gauss(0, 0.01)
        bars.append(
            {
                "open": price,
                "high": price * 1.005,
                "low": price * 0.995,
                "close": price,
                "volume": 1000 + index,
                "timestamp": 1_700_000_000 + 60 * index,
            }
        )
    return bars


def test_train_fits_a_real_perpetual_model_and_predicts() -> None:
    bars = _random_walk_bars(240)
    generator = SignalGenerator()

    result = generator.train(bars, lookahead=5, budget=0.3)

    assert generator.is_trained
    assert isinstance(generator._model, PerpetualClassifier)
    assert generator._model.features == generator._feature_names
    assert generator._model.labels == ["SELL", "HOLD", "BUY"]
    assert generator._model.budget == pytest.approx(0.3)
    assert result["training_rows"] > 0
    assert result["validation_rows"] > 0
    assert 0.0 <= result["train_accuracy"] <= 1.0
    assert 0.0 <= result["test_accuracy"] <= 1.0
    assert set(result["feature_importances"]) == set(generator._feature_names)

    signal = generator.predict(bars[-60:], symbol="NIFTY")
    assert signal.error == ""
    assert signal.action in {"SELL", "HOLD", "BUY"}
    assert len(signal.probabilities) == 3
    assert abs(sum(signal.probabilities) - 1.0) < 1e-9
    assert abs(sum(signal.feature_importance.values()) - 1.0) < 1e-9


def test_the_same_bars_train_the_same_model() -> None:
    bars = _random_walk_bars(240)
    first, second = SignalGenerator(), SignalGenerator()
    first.train(bars, lookahead=5, seed=3)
    second.train(bars, lookahead=5, seed=3)
    assert first._model.model_sha256 == second._model.model_sha256


def test_lightgbm_settings_are_refused() -> None:
    with pytest.raises(ValueError, match="not n_estimators, num_leaves"):
        SignalGenerator().train(_random_walk_bars(240), n_estimators=20, num_leaves=15)


def test_training_never_imports_lightgbm(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setitem(sys.modules, "lightgbm", None)
    generator = SignalGenerator()
    generator.train(_random_walk_bars(240), lookahead=5)
    assert generator.is_trained


def test_a_saved_model_reloads_under_its_digests(tmp_path: Path) -> None:
    bars = _random_walk_bars(240)
    generator = SignalGenerator()
    generator.train(bars, lookahead=5)
    path = tmp_path / "signal_model.joblib"
    generator.save(str(path), export_copy=False)

    loaded = SignalGenerator()
    loaded.load(str(path))
    assert isinstance(loaded._model, PerpetualClassifier)
    assert loaded._model.model_sha256 == generator._model.model_sha256
    assert loaded.predict(bars[-60:]).probabilities == generator.predict(bars[-60:]).probabilities

    # The same bytes through the guarded bundle path.
    model_bytes = path.read_bytes()
    bundled = SignalGenerator()
    bundled.load_guarded_bytes(model_bytes, hashlib.sha256(model_bytes).hexdigest(), source_name="bundle")
    assert bundled._model.model_sha256 == generator._model.model_sha256


def test_a_pickled_model_whose_text_changed_is_refused() -> None:
    generator = SignalGenerator()
    generator.train(_random_walk_bars(240), lookahead=5)
    state = generator._model.__getstate__()
    tampered = PerpetualClassifier.__new__(PerpetualClassifier)
    with pytest.raises(ValueError, match="SHA-256"):
        tampered.__setstate__({**state, "model_json": state["model_json"].replace("{", "{ ", 1)})
    with pytest.raises(ValueError, match="model and manifest texts only"):
        tampered.__setstate__({**state, "extra": "x"})


def test_a_payload_whose_manifest_disagrees_is_refused(tmp_path: Path) -> None:
    generator = SignalGenerator()
    generator.train(_random_walk_bars(240), lookahead=5)
    path = tmp_path / "signal_model.joblib"
    payload = {
        "model": generator._model,
        "feature_names": list(reversed(generator._feature_names)),
        "feature_semantics": "canonical",
        "probability_labels": ["SELL", "HOLD", "BUY"],
    }
    with path.open("wb") as handle:
        pickle.dump(payload, handle)
    Path(f"{path}.sha256").write_text(hashlib.sha256(path.read_bytes()).hexdigest(), encoding="ascii")
    with pytest.raises(ValueError, match="do not match its Perpetual manifest"):
        SignalGenerator().load(str(path))


def test_a_model_saved_by_a_removed_trainer_asks_for_retraining(tmp_path: Path) -> None:
    # A pickle naming a module FlintTrade no longer ships, as an old LightGBM
    # model's does.
    path = tmp_path / "old.joblib"
    path.write_bytes(
        b"\x80\x04\x95\x1d\x00\x00\x00\x00\x00\x00\x00\x8c\x0bno_such_mod\x94\x8c\x07Booster\x94\x93\x94."
    )
    Path(f"{path}.sha256").write_text(hashlib.sha256(path.read_bytes()).hexdigest(), encoding="ascii")
    with pytest.raises(ValueError, match="no longer uses; train the signal model again"):
        SignalGenerator().load(str(path))


def test_strategy_optimiser_trial_trains_a_real_perpetual_model() -> None:
    from flinttrade_ai.hyperopt_strategy import StrategyOptimiser, _accuracy_loss

    optimiser = StrategyOptimiser(_random_walk_bars(240), lookahead=5)

    loss = optimiser._evaluate({"budget": 0.3}, _accuracy_loss)

    # Accuracy loss is negative accuracy, so lower is better.
    assert -1.0 <= loss <= 0.0
    with pytest.raises(ValueError, match="not num_leaves"):
        optimiser._evaluate({"num_leaves": 15}, _accuracy_loss)
