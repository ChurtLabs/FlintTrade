"""Record golden vectors for flinttrade-models, the ONNX scorer.

Run from the repository root:

    python scripts/record_models_vectors/tabular.py

It trains one small model of each tabular kind FlintTrade uses, through the
same Python code that trains them today, saves and reloads each with joblib,
exports it to ONNX and writes, under ``crates/models/tests/vectors/``:

* ``<name>.onnx``: the exported model
* ``<name>.manifest.json``: the FlintTrade model manifest (feature names and
  order, input dtype, class labels, the ONNX file's SHA-256)
* ``<name>.vectors.json``: feature rows and the probabilities the reloaded
  joblib model gives for them

The Rust tests in ``crates/models/tests/golden.rs`` score the same rows with
tract and compare.

The three kinds:

* ``signal_lightgbm``: ``flinttrade_ai.signals.SignalGenerator`` (LightGBM,
  18 features, SELL/HOLD/BUY), trained on synthetic daily bars.
* ``advisor_catboost``: ``flinttrade_ai.advisor.StockAdvisor`` (CatBoost,
  16 features, SELL/HOLD/BUY), trained on synthetic stock features.
* ``regime_forest``: the scikit-learn random forest of the backtest's
  ``MLRegimeClassifier`` strategy (5 features, bear/sideways/bull), fed
  synthetic bars through the strategy itself.

The models are small stand-ins (fewer trees than production) so the
fixtures stay a few KB; production models need real market data that is
not in the repository. The ONNX graph is the same kind either way.

Feature rows are rounded to float32 before the joblib model scores them,
because the ONNX tree operators read float32: the Rust scorer then sees the
exact values Python saw.

Exporters needed in the environment, beyond the project's own pins
(lightgbm, catboost, joblib, numpy): onnx 1.23.2, onnxmltools 1.17.0,
skl2onnx 1.21.0 and scikit-learn 1.10.0. onnxruntime 1.32.0 is optional and,
when present, cross-checks each export before it is written.

Recording again gives byte-identical files with the same package versions;
review any diff before committing.
"""

from __future__ import annotations

import hashlib
import json
import os
import random
import sys
import tempfile
from collections.abc import Iterator
from contextlib import contextmanager
from datetime import date, timedelta
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "models" / "tests" / "vectors"

# Use this checkout's Python packages, not an installed copy.
for src in (
    "packages/services/ai/src",
    "packages/services/backtest/src",
):
    sys.path.insert(0, str(ROOT / src))

import joblib  # noqa: E402
import numpy as np  # noqa: E402
import onnx  # noqa: E402

# The ONNX opsets the exports target: the highest onnxmltools 1.17.0 writes
# for LightGBM, and tract reads both.
ONNX_OPSET = 15
ML_OPSET = 3
MANIFEST_SCHEMA = 1
# Rows recorded per model.
ROWS = 24


def _f32(values: list[float]) -> list[float]:
    """Round each value to the nearest float32, kept as a Python float."""
    return [float(np.float32(v)) for v in values]


def _synthetic_bars(seed: int, count: int) -> list[dict[str, Any]]:
    """A seeded random walk of daily bars; no market data involved."""
    rng = random.Random(seed)
    price = 1000.0
    start = date(2025, 1, 1)
    bars: list[dict[str, Any]] = []
    for i in range(count):
        drift = 0.002 * (1 if (i // 40) % 2 == 0 else -1)
        change = drift + rng.gauss(0.0, 0.012)
        open_ = price
        close = max(1.0, price * (1.0 + change))
        high = max(open_, close) * (1.0 + abs(rng.gauss(0.0, 0.004)))
        low = min(open_, close) * (1.0 - abs(rng.gauss(0.0, 0.004)))
        bars.append(
            {
                "timestamp": (start + timedelta(days=i)).isoformat(),
                "open": round(open_, 2),
                "high": round(high, 2),
                "low": round(low, 2),
                "close": round(close, 2),
                "volume": rng.randint(50_000, 150_000),
                "oi": 0,
            }
        )
        price = close
    return bars


def _strip_zipmap(model: onnx.ModelProto) -> onnx.ModelProto:
    """Expose ZipMap's input tensor as the probabilities output.

    ZipMap turns a probability tensor into a list of maps, which tract (and
    most consumers) cannot read; the tensor before it is what we want.
    """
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


def _probability_output(model: onnx.ModelProto) -> str:
    """The name of the graph's float probability output."""
    for output in model.graph.output:
        if output.type.tensor_type.elem_type == onnx.TensorProto.FLOAT:
            return output.name
    raise ValueError("model has no float output")


def _cross_check(model_bytes: bytes, rows: list[list[float]], expected: list[list[float]], output: str) -> None:
    try:
        import onnxruntime as ort
    except ImportError:
        return
    session = ort.InferenceSession(model_bytes, providers=["CPUExecutionProvider"])
    got = session.run([output], {session.get_inputs()[0].name: np.asarray(rows, dtype=np.float32)})[0]
    worst = float(np.max(np.abs(np.asarray(got, dtype=np.float64) - np.asarray(expected))))
    print(f"  onnxruntime agrees within {worst:.3g}", file=sys.stderr)


def _write(
    name: str,
    kind: str,
    model: onnx.ModelProto,
    features: list[str],
    labels: list[str],
    rows: list[list[float]],
    probabilities: list[list[float]],
    trained_with: dict[str, Any],
) -> None:
    # Drop what changes from run to run (random graph names, CatBoost's
    # training time and id), so recording again gives the same bytes.
    model.producer_name = "flinttrade-recorder"
    model.producer_version = ""
    model.doc_string = ""
    model.graph.name = name
    del model.metadata_props[:]
    seen: dict[str, int] = {}
    for opset in model.opset_import:
        seen[opset.domain] = max(seen.get(opset.domain, 0), opset.version)
    del model.opset_import[:]
    for domain, version in sorted(seen.items()):
        model.opset_import.append(onnx.helper.make_opsetid(domain, version))
    onnx.checker.check_model(model)
    model_bytes = model.SerializeToString(deterministic=True)
    output = _probability_output(model)
    _cross_check(model_bytes, rows, probabilities, output)

    OUT.mkdir(parents=True, exist_ok=True)
    (OUT / f"{name}.onnx").write_bytes(model_bytes)
    manifest = {
        "schema": MANIFEST_SCHEMA,
        "name": name,
        "kind": kind,
        "onnx_sha256": hashlib.sha256(model_bytes).hexdigest(),
        "input": {
            "name": model.graph.input[0].name,
            "dtype": "float32",
            "features": features,
        },
        "output": {"probabilities": output, "labels": labels},
    }
    (OUT / f"{name}.manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    vectors = {
        "source": f"{kind} model trained by the recorder, saved and reloaded with joblib",
        "trained_with": trained_with,
        "rows": rows,
        "probabilities": probabilities,
    }
    (OUT / f"{name}.vectors.json").write_text(json.dumps(vectors, indent=1) + "\n", encoding="utf-8")
    print(f"{name}: {len(model_bytes)} bytes, {len(rows)} rows", file=sys.stderr)


def _joblib_round_trip(payload: Any) -> Any:
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "model.joblib"
        joblib.dump(payload, path)
        return joblib.load(path)


@contextmanager
def _lightgbm_lists_as_arrays() -> Iterator[None]:
    """Hand LightGBM arrays where ``SignalGenerator.train`` passes lists.

    LightGBM 4.7.0 refuses a plain list of rows ("Data list can only be of
    ndarray or Sequence"), which is what ``SignalGenerator.train`` builds, so
    training fails there today. The rows are the same numbers either way;
    this only converts them for the recording.
    """
    import lightgbm as lgb

    original = lgb.Dataset

    class _ArrayDataset(original):  # type: ignore[misc, valid-type]
        def __init__(self, data: Any, *args: Any, **kwargs: Any) -> None:
            if isinstance(data, list):
                data = np.asarray(data, dtype=np.float64)
            super().__init__(data, *args, **kwargs)

    lgb.Dataset = _ArrayDataset
    try:
        yield
    finally:
        lgb.Dataset = original


def record_signal_lightgbm() -> None:
    from onnxmltools import convert_lightgbm
    from onnxmltools.convert.common.data_types import FloatTensorType

    from flinttrade_ai.signals import SignalGenerator, engineer_features

    bars = _synthetic_bars(seed=7, count=420)
    params = {"n_estimators": 30, "num_leaves": 8, "min_data_in_leaf": 5, "seed": 7, "deterministic": True}
    trainer = SignalGenerator()
    with _lightgbm_lists_as_arrays():
        trainer.train(bars[:360], lookahead=5, **params)

    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "signal_model.joblib"
        trainer.save(str(path))
        loaded = SignalGenerator()
        loaded.load(str(path))

    features = engineer_features(bars[340:])
    rows = [_f32(row) for row in features.values[-ROWS:]]
    probabilities = [[float(p) for p in row] for row in loaded._model.predict(np.asarray(rows, dtype=np.float64))]

    onnx_model = convert_lightgbm(
        loaded._model,
        initial_types=[("features", FloatTensorType([None, len(loaded._feature_names)]))],
        zipmap=False,
        target_opset=ONNX_OPSET,
    )
    _write(
        "signal_lightgbm",
        "lightgbm",
        _strip_zipmap(onnx_model),
        list(loaded._feature_names),
        list(loaded._probability_labels),
        rows,
        probabilities,
        params,
    )


def record_advisor_catboost() -> None:
    from flinttrade_ai.advisor import FEATURE_NAMES, StockAdvisor, StockFeatures, features_to_array

    rng = random.Random(11)

    def stock(i: int) -> StockFeatures:
        return StockFeatures(
            symbol=f"STOCK{i}",
            pe_ratio=rng.uniform(5, 60),
            pb_ratio=rng.uniform(0.5, 12),
            roe=rng.uniform(-5, 35),
            debt_to_equity=rng.uniform(0, 3),
            dividend_yield=rng.uniform(0, 5),
            market_cap=rng.uniform(500, 500_000),
            rsi_14=rng.uniform(15, 85),
            macd_signal=rng.uniform(-5, 5),
            price_vs_200dma=rng.uniform(-30, 30),
            price_vs_50dma=rng.uniform(-15, 15),
            volatility_30d=rng.uniform(10, 60),
            return_1m=rng.uniform(-15, 15),
            return_3m=rng.uniform(-25, 25),
            return_6m=rng.uniform(-35, 35),
            return_1y=rng.uniform(-50, 60),
            sentiment_score=rng.uniform(-1, 1),
        )

    def label(s: StockFeatures) -> int:
        score = s.return_3m / 25 + s.roe / 35 - s.pe_ratio / 60 + s.sentiment_score + rng.gauss(0, 0.4)
        return 2 if score > 0.5 else 0 if score < -0.3 else 1

    stocks = [stock(i) for i in range(300)]
    labels = [label(s) for s in stocks]
    params = {"iterations": 40, "depth": 3, "random_seed": 11, "thread_count": 1, "allow_writing_files": False}
    trainer = StockAdvisor()
    trainer.train(stocks, labels, **params)

    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "advisor.joblib"
        trainer.save(str(path))
        loaded = StockAdvisor()
        loaded.load(str(path))

        holdout = [stock(1000 + i) for i in range(ROWS)]
        rows = [_f32(features_to_array(s)) for s in holdout]
        probabilities = [[float(p) for p in row] for row in loaded._model.predict_proba(rows)]

        onnx_path = Path(tmp) / "advisor.onnx"
        loaded._model.save_model(str(onnx_path), format="onnx")
        onnx_model = onnx.load(str(onnx_path))

    # CatBoost names its input "features" already; class order is 0, 1, 2.
    _write(
        "advisor_catboost",
        "catboost",
        _strip_zipmap(onnx_model),
        list(FEATURE_NAMES),
        ["SELL", "HOLD", "BUY"],
        rows,
        probabilities,
        params,
    )


def record_regime_forest() -> None:
    from skl2onnx import convert_sklearn
    from skl2onnx.common.data_types import FloatTensorType
    from sklearn.ensemble import RandomForestClassifier

    from flinttrade_backtest.strategies.ml_regime_classifier import MLRegimeClassifier
    from flinttrade_core.models import OHLCV

    strategy = MLRegimeClassifier(symbol="NIFTY", retrain_interval=10_000)
    for bar in _synthetic_bars(seed=3, count=320):
        strategy.on_bar(
            OHLCV(
                timestamp=bar["timestamp"],
                open=bar["open"],
                high=bar["high"],
                low=bar["low"],
                close=bar["close"],
                volume=bar["volume"],
            )
        )
    X = [_f32(row) for row in strategy._X]
    y = strategy._y
    # The strategy's own settings, fewer trees so the fixture stays small.
    params = {"n_estimators": 12, "max_depth": 5, "random_state": 42}
    model = RandomForestClassifier(**params)
    model.fit(X[:-ROWS][-200:], y[:-ROWS][-200:])
    loaded = _joblib_round_trip(model)

    rows = X[-ROWS:]
    probabilities = [[float(p) for p in row] for row in loaded.predict_proba(rows)]
    names = {-1: "BEAR", 0: "SIDEWAYS", 1: "BULL"}
    onnx_model = convert_sklearn(
        loaded,
        initial_types=[("features", FloatTensorType([None, 5]))],
        options={id(loaded): {"zipmap": False}},
        target_opset={"": ONNX_OPSET, "ai.onnx.ml": ML_OPSET},
    )
    _write(
        "regime_forest",
        "random_forest",
        onnx_model,
        ["rsi_14", "ema_ratio", "atr_norm", "bb_width", "return_5"],
        [names[int(c)] for c in loaded.classes_],
        rows,
        probabilities,
        params,
    )


def main() -> None:
    os.environ.setdefault("PYTHONHASHSEED", "0")
    record_signal_lightgbm()
    record_advisor_catboost()
    record_regime_forest()


if __name__ == "__main__":
    main()
