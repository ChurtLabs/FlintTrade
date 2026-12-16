"""SignalGenerator trains for real against the pinned LightGBM."""

from __future__ import annotations

import random
from typing import Any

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


def test_train_fits_a_real_lightgbm_model_and_predicts() -> None:
    bars = _random_walk_bars(240)
    generator = SignalGenerator()

    result = generator.train(bars, lookahead=5, n_estimators=20)

    assert generator.is_trained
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


def test_strategy_optimiser_trial_trains_a_real_lightgbm_model() -> None:
    from flinttrade_ai.hyperopt_strategy import StrategyOptimiser, _accuracy_loss

    optimiser = StrategyOptimiser(_random_walk_bars(240), lookahead=5)

    loss = optimiser._evaluate({"n_estimators": 20, "num_leaves": 15}, _accuracy_loss)

    # Accuracy loss is negative accuracy, so lower is better.
    assert -1.0 <= loss <= 0.0
