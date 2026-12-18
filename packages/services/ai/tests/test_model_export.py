"""ONNX copies of saved tabular models (flinttrade_ai.model_export).

Every file here is written under ``tmp_path``; nothing is tracked.
"""

from __future__ import annotations

import hashlib
import json
import random
from datetime import date, datetime, timedelta, timezone
from pathlib import Path
from typing import Any

import pytest

np = pytest.importorskip("numpy")
pytest.importorskip("onnx")
pytest.importorskip("onnxmltools")
pytest.importorskip("skl2onnx")
pytest.importorskip("sklearn")
lgb = pytest.importorskip("lightgbm")
pytest.importorskip("catboost")

from onnx.reference import ReferenceEvaluator  # noqa: E402

from flinttrade_ai import model_export  # noqa: E402

# The exact keys flinttrade-models reads; it rejects any other.
MANIFEST_KEYS = {"schema", "name", "kind", "onnx_sha256", "input", "output"}
INPUT_KEYS = {"name", "dtype", "features"}
OUTPUT_KEYS = {"probabilities", "labels"}


def _bars(count: int, seed: int = 5) -> list[dict[str, Any]]:
    """A seeded random walk of daily bars; no market data involved."""
    rng = random.Random(seed)
    price = 1000.0
    start = date(2025, 1, 1)
    bars: list[dict[str, Any]] = []
    for index in range(count):
        drift = 0.002 if (index // 30) % 2 == 0 else -0.002
        close = max(1.0, price * (1.0 + drift + rng.gauss(0.0, 0.012)))
        bars.append(
            {
                "timestamp": (start + timedelta(days=index)).isoformat(),
                "open": round(price, 2),
                "high": round(max(price, close) * 1.003, 2),
                "low": round(min(price, close) * 0.997, 2),
                "close": round(close, 2),
                "volume": rng.randint(50_000, 150_000),
                "oi": 0,
            }
        )
        price = close
    return bars


def _signal_generator(seed: int = 5) -> Any:
    """A canonical SignalGenerator holding a small real LightGBM booster."""
    from flinttrade_ai.signals import SignalGenerator, engineer_features

    features = engineer_features(_bars(240, seed))
    X = np.asarray(features.values, dtype=np.float64)
    y = np.random.default_rng(seed).integers(0, 3, size=len(X))
    params = {
        "objective": "multiclass",
        "num_class": 3,
        "verbosity": -1,
        "num_leaves": 8,
        "min_data_in_leaf": 5,
        "seed": seed,
        "deterministic": True,
    }
    booster = lgb.train(params, lgb.Dataset(X, label=y, feature_name=features.names), num_boost_round=15)
    generator = SignalGenerator()
    generator._model = booster
    generator._feature_names = list(features.names)
    generator._evaluation_rows = [list(row) for row in features.values[-20:]]
    return generator


def _stock_features(count: int, seed: int) -> tuple[list[Any], list[int]]:
    from flinttrade_ai.advisor import StockFeatures

    rng = random.Random(seed)
    stocks: list[Any] = []
    labels: list[int] = []
    for index in range(count):
        stock = StockFeatures(
            symbol=f"STOCK{index}",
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
        score = stock.return_3m / 25 + stock.roe / 35 - stock.pe_ratio / 60 + stock.sentiment_score
        labels.append(2 if score > 0.5 else 0 if score < -0.3 else 1)
        stocks.append(stock)
    return stocks, labels


def _trained_advisor() -> Any:
    from flinttrade_ai.advisor import StockAdvisor

    stocks, labels = _stock_features(160, seed=11)
    advisor = StockAdvisor()
    advisor.train(stocks, labels, iterations=25, depth=3, random_seed=11, thread_count=1, allow_writing_files=False)
    return advisor


def _random_forest() -> tuple[Any, Any]:
    from sklearn.ensemble import RandomForestClassifier

    rng = np.random.default_rng(3)
    X = rng.normal(size=(200, 5)).astype(np.float32)
    y = np.where(X[:, 0] + 0.5 * X[:, 1] > 0.4, 1, np.where(X[:, 0] < -0.4, -1, 0))
    model = RandomForestClassifier(n_estimators=8, max_depth=5, random_state=42)
    model.fit(X[:160], y[:160])
    return model, X[160:]


def _read_manifest(path: Path) -> dict[str, Any]:
    text = path.read_text(encoding="utf-8")
    manifest = json.loads(text)
    # Written exactly as the recorder writes it.
    assert text == json.dumps(manifest, indent=2) + "\n"
    return manifest


def _assert_manifest(manifest_path: Path, onnx_path: Path, *, name: str, kind: str, features: list[str]) -> dict:
    manifest = _read_manifest(manifest_path)
    assert set(manifest) == MANIFEST_KEYS
    assert set(manifest["input"]) == INPUT_KEYS
    assert set(manifest["output"]) == OUTPUT_KEYS
    assert manifest["schema"] == 1
    assert manifest["name"] == name
    assert manifest["kind"] == kind
    assert manifest["input"] == {"name": "features", "dtype": "float32", "features": features}
    digest = manifest["onnx_sha256"]
    assert len(digest) == 64 and set(digest) <= set("0123456789abcdef")
    assert digest == hashlib.sha256(onnx_path.read_bytes()).hexdigest()
    labels = manifest["output"]["labels"]
    assert labels and len(set(labels)) == len(labels)
    return manifest


def _onnx_scores(onnx_path: Path, output: str, rows: Any) -> Any:
    evaluator = ReferenceEvaluator(str(onnx_path))
    (result,) = evaluator.run([output], {"features": np.asarray(rows, dtype=np.float32)})
    return np.asarray(result, dtype=np.float64)


def _leftovers(folder: Path) -> list[str]:
    return sorted(path.name for path in folder.iterdir() if path.name.endswith(".tmp"))


def test_signal_generator_save_writes_onnx_copy_and_manifest(tmp_path: Path) -> None:
    from flinttrade_ai.signals import SignalGenerator

    generator = _signal_generator()
    joblib_path = tmp_path / "signal_model.joblib"
    generator.save(str(joblib_path))

    onnx_path = tmp_path / "signal_model.onnx"
    manifest_path = tmp_path / "signal_model.manifest.json"
    assert joblib_path.is_file() and Path(f"{joblib_path}.sha256").is_file()
    assert generator.last_onnx_export is not None and generator.last_onnx_export.written
    assert generator.last_onnx_export.rows_checked == 20 + model_export.SAMPLE_ROWS
    assert generator.last_onnx_export.max_gap is not None
    assert generator.last_onnx_export.max_gap <= model_export.MAX_PROBABILITY_GAP
    manifest = _assert_manifest(
        manifest_path, onnx_path, name="signal_model", kind="lightgbm", features=generator._feature_names
    )
    assert manifest["output"]["labels"] == ["SELL", "HOLD", "BUY"]
    assert _leftovers(tmp_path) == []

    # The ONNX copy scores fresh rows like the saved joblib model.
    loaded = SignalGenerator()
    loaded.load(str(joblib_path))
    rows = np.asarray(generator._evaluation_rows, dtype=np.float32) * np.float32(1.01)
    expected = loaded._model.predict(rows.astype(np.float64))
    got = _onnx_scores(onnx_path, manifest["output"]["probabilities"], rows)
    assert np.max(np.abs(got - expected)) <= 1e-5


def test_stock_advisor_save_writes_onnx_copy_and_manifest(tmp_path: Path) -> None:
    from flinttrade_ai.advisor import FEATURE_NAMES, StockAdvisor, features_to_array

    advisor = _trained_advisor()
    joblib_path = tmp_path / "advisor.joblib"
    advisor.save(str(joblib_path))

    onnx_path = tmp_path / "advisor.onnx"
    assert advisor.last_onnx_export is not None and advisor.last_onnx_export.written, advisor.last_onnx_export
    manifest = _assert_manifest(
        tmp_path / "advisor.manifest.json", onnx_path, name="advisor", kind="catboost", features=list(FEATURE_NAMES)
    )
    assert manifest["output"]["labels"] == ["SELL", "HOLD", "BUY"]

    loaded = StockAdvisor()
    loaded.load(str(joblib_path))
    holdout, _ = _stock_features(24, seed=99)
    rows = np.asarray([features_to_array(stock) for stock in holdout], dtype=np.float32)
    expected = loaded._model.predict_proba(rows.astype(np.float64))
    got = _onnx_scores(onnx_path, manifest["output"]["probabilities"], rows)
    assert np.max(np.abs(got - expected)) <= 1e-5


def test_random_forest_export_writes_onnx_copy_and_manifest(tmp_path: Path) -> None:
    import joblib

    model, holdout = _random_forest()
    joblib_path = tmp_path / "regime_forest.joblib"
    joblib.dump(model, joblib_path)
    names = {-1: "BEAR", 0: "SIDEWAYS", 1: "BULL"}
    features = ["rsi_14", "ema_ratio", "atr_norm", "bb_width", "return_5"]
    result = model_export.export_random_forest(
        joblib.load(joblib_path),
        joblib_path,
        features=features,
        labels=[names[int(c)] for c in model.classes_],
        check_rows=holdout.tolist(),
    )

    assert result.written, result.reason
    onnx_path = tmp_path / "regime_forest.onnx"
    manifest = _assert_manifest(
        tmp_path / "regime_forest.manifest.json",
        onnx_path,
        name="regime_forest",
        kind="random_forest",
        features=features,
    )
    assert manifest["output"]["labels"] == ["BEAR", "SIDEWAYS", "BULL"]
    got = _onnx_scores(onnx_path, manifest["output"]["probabilities"], holdout)
    assert np.max(np.abs(got - model.predict_proba(holdout))) <= 1e-5


def test_export_is_reproducible_and_records_its_producer(tmp_path: Path) -> None:
    import onnx

    generator = _signal_generator()
    first, second = tmp_path / "a", tmp_path / "b"
    first.mkdir()
    second.mkdir()
    generator.save(str(first / "signal_model.joblib"))
    generator.save(str(second / "signal_model.joblib"))

    assert (first / "signal_model.onnx").read_bytes() == (second / "signal_model.onnx").read_bytes()
    assert (first / "signal_model.manifest.json").read_bytes() == (second / "signal_model.manifest.json").read_bytes()
    model = onnx.load(str(first / "signal_model.onnx"))
    assert model.producer_name == "flinttrade"
    assert model.graph.name == "signal_model"
    properties = {prop.key: prop.value for prop in model.metadata_props}
    assert properties["flinttrade.kind"] == "lightgbm"
    assert properties["flinttrade.exporter.onnxmltools"] != "unknown"
    assert int(properties["flinttrade.rows_checked"]) > 0
    assert not any(node.op_type == "ZipMap" for node in model.graph.node)
    opsets = {opset.domain: opset.version for opset in model.opset_import}
    assert opsets[""] <= model_export.ONNX_OPSET


def test_manifest_round_trips_through_the_rust_schema(tmp_path: Path) -> None:
    generator = _signal_generator()
    generator.save(str(tmp_path / "signal_model.joblib"))
    manifest_path = tmp_path / "signal_model.manifest.json"
    manifest = _read_manifest(manifest_path)

    # Every value is one flinttrade-models accepts, and nothing else is present.
    assert manifest["kind"] in {"lightgbm", "catboost", "random_forest"}
    assert manifest["input"]["dtype"] == "float32"
    assert all(isinstance(name, str) and name for name in manifest["input"]["features"])
    assert len(set(manifest["input"]["features"])) == len(manifest["input"]["features"])
    reread = json.loads(json.dumps(manifest))
    assert reread == manifest
    assert (json.dumps(reread, indent=2) + "\n").encode("utf-8") == manifest_path.read_bytes()


def test_onnx_paths_name_the_files_after_the_saved_model() -> None:
    assert model_export.onnx_paths("/w/models/signal_model.joblib") == (
        Path("/w/models/signal_model.onnx"),
        Path("/w/models/signal_model.manifest.json"),
    )
    bundle = "/w/models/signal_model_NSE_NIFTY_abcd.bundle"
    assert model_export.onnx_paths(bundle)[1].name == "signal_model_NSE_NIFTY_abcd.manifest.json"


def _plant_stale_copy(joblib_path: Path) -> tuple[Path, Path]:
    onnx_path, manifest_path = model_export.onnx_paths(joblib_path)
    onnx_path.write_bytes(b"old model")
    manifest_path.write_text("{}", encoding="utf-8")
    return onnx_path, manifest_path


def test_export_refuses_when_the_onnx_copy_disagrees(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    from flinttrade_ai.signals import SignalGenerator

    real_scores = model_export._reference_scores

    def disagreeing_scores(model: Any, output: str, rows: Any) -> Any:
        return real_scores(model, output, rows) + 2e-5

    monkeypatch.setattr(model_export, "_reference_scores", disagreeing_scores)
    generator = _signal_generator()
    joblib_path = tmp_path / "signal_model.joblib"
    onnx_path, manifest_path = _plant_stale_copy(joblib_path)

    generator.save(str(joblib_path))

    result = generator.last_onnx_export
    assert result is not None and not result.written
    assert "disagrees" in result.reason
    assert not onnx_path.exists() and not manifest_path.exists()
    assert _leftovers(tmp_path) == []
    # The joblib save itself stands and loads.
    loaded = SignalGenerator()
    loaded.load(str(joblib_path))
    assert loaded.is_trained


def test_export_refuses_a_gap_just_over_the_limit(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    model, holdout = _random_forest()
    real_scores = model_export._reference_scores
    monkeypatch.setattr(
        model_export,
        "_reference_scores",
        lambda graph, output, rows: real_scores(graph, output, rows) + model_export.MAX_PROBABILITY_GAP * 1.5,
    )
    result = model_export.export_random_forest(
        model, tmp_path / "forest.joblib", features=["a", "b", "c", "d", "e"], labels=["BEAR", "SIDEWAYS", "BULL"]
    )
    assert not result.written
    assert "disagrees" in result.reason


def test_failed_export_leaves_the_signal_save_intact(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    import onnxmltools

    from flinttrade_ai.signals import SignalGenerator

    def broken_converter(*_args: Any, **_kwargs: Any) -> Any:
        raise RuntimeError("converter broke")

    monkeypatch.setattr(onnxmltools, "convert_lightgbm", broken_converter)
    generator = _signal_generator()
    joblib_path = tmp_path / "signal_model.joblib"
    onnx_path, manifest_path = _plant_stale_copy(joblib_path)

    generator.save(str(joblib_path))

    assert generator.last_onnx_export is not None and not generator.last_onnx_export.written
    assert "converter broke" in generator.last_onnx_export.reason
    assert not onnx_path.exists() and not manifest_path.exists()
    sidecar = Path(f"{joblib_path}.sha256")
    assert sidecar.read_text(encoding="ascii") == hashlib.sha256(joblib_path.read_bytes()).hexdigest()
    loaded = SignalGenerator()
    loaded.load(str(joblib_path))
    assert loaded.is_trained


def test_failed_export_leaves_the_advisor_save_intact(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    from flinttrade_ai.advisor import StockAdvisor

    def broken_export(*_args: Any, **_kwargs: Any) -> Any:
        raise RuntimeError("export broke")

    monkeypatch.setattr("flinttrade_ai.advisor.export_catboost", broken_export)
    advisor = _trained_advisor()
    joblib_path = tmp_path / "advisor.joblib"
    onnx_path, manifest_path = _plant_stale_copy(joblib_path)

    advisor.save(str(joblib_path))

    assert advisor.last_onnx_export is not None and not advisor.last_onnx_export.written
    assert not onnx_path.exists() and not manifest_path.exists()
    loaded = StockAdvisor()
    loaded.load(str(joblib_path))
    assert loaded.is_trained


def test_missing_export_packages_skip_the_copy(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(model_export, "_installed", lambda package: package != "skl2onnx")
    generator = _signal_generator()
    generator.save(str(tmp_path / "signal_model.joblib"))
    result = generator.last_onnx_export
    assert result is not None and not result.written
    assert "skl2onnx" in result.reason
    assert (tmp_path / "signal_model.joblib").is_file()
    assert not (tmp_path / "signal_model.onnx").exists()


class _NotABooster:
    """A stand-in model that is not a LightGBM booster."""

    def predict(self, rows: list[list[float]]) -> list[list[float]]:
        return [[0.2, 0.3, 0.5] for _ in rows]


def test_legacy_or_untrained_models_get_no_copy(tmp_path: Path) -> None:
    from flinttrade_ai.advisor import StockAdvisor
    from flinttrade_ai.signals import SignalGenerator

    generator = SignalGenerator()
    generator._model = _NotABooster()
    generator._feature_names = ["a", "b"]
    joblib_path = tmp_path / "signal_model.joblib"
    _plant_stale_copy(joblib_path)
    generator.save(str(joblib_path))
    assert generator.last_onnx_export is not None and not generator.last_onnx_export.written
    assert not (tmp_path / "signal_model.onnx").exists()
    assert not (tmp_path / "signal_model.manifest.json").exists()

    advisor = StockAdvisor()
    advisor.save(str(tmp_path / "advisor.joblib"))
    assert advisor.last_onnx_export is not None and not advisor.last_onnx_export.written


def _retrainer(tmp_path: Path) -> Any:
    from flinttrade_ai.signal_retraining import RetrainConfig, SignalRetrainer

    return SignalRetrainer(
        RetrainConfig(model_dir=tmp_path, min_accuracy=0.55, min_training_rows=30),
        instruments=[{"symbol": "NIFTY", "exchange": "NSE_INDEX"}],
        data_fetcher=lambda _symbol, _exchange, _days: [],
        clock=lambda: datetime(2026, 12, 1, 10, 30, tzinfo=timezone(timedelta(hours=5, minutes=30))),
    )


def _baseline(generator: Any) -> Any:
    from flinttrade_ai.signals import FeatureSet

    return FeatureSet(names=list(generator._feature_names), values=[list(row) for row in generator._evaluation_rows])


def test_adopted_signal_bundle_gets_an_onnx_copy(tmp_path: Path) -> None:
    retrainer = _retrainer(tmp_path)
    generator = _signal_generator()
    retrainer._promote("NIFTY", "NSE_INDEX", generator, _baseline(generator))

    bundle = retrainer.model_path("NIFTY", "NSE_INDEX")
    assert bundle.is_file()
    onnx_path, manifest_path = model_export.onnx_paths(bundle)
    assert generator.last_onnx_export is not None and generator.last_onnx_export.written
    _assert_manifest(
        manifest_path, onnx_path, name=bundle.stem, kind="lightgbm", features=list(generator._feature_names)
    )
    # Only the published files are left: no copy beside a temporary file.
    names = sorted(path.name for path in tmp_path.iterdir())
    assert names == sorted([bundle.name, onnx_path.name, manifest_path.name])


def test_failed_export_leaves_the_adoption_intact(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    import onnxmltools

    def broken_converter(*_args: Any, **_kwargs: Any) -> Any:
        raise RuntimeError("converter broke")

    monkeypatch.setattr(onnxmltools, "convert_lightgbm", broken_converter)
    retrainer = _retrainer(tmp_path)
    bundle = retrainer.model_path("NIFTY", "NSE_INDEX")
    _plant_stale_copy(bundle)
    generator = _signal_generator()

    retrainer._promote("NIFTY", "NSE_INDEX", generator, _baseline(generator))

    assert bundle.is_file()
    assert retrainer.get_generator("NIFTY", "NSE_INDEX") is generator
    assert generator.last_onnx_export is not None and not generator.last_onnx_export.written
    assert sorted(path.name for path in tmp_path.iterdir()) == [bundle.name]
