"""Copies of saved tabular models (flinttrade_ai.model_export): the signal
model's Perpetual copy, and the ONNX copies of the advisor and the forest.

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
pytest.importorskip("catboost")

from onnx.reference import ReferenceEvaluator  # noqa: E402

from flinttrade_ai import model_export  # noqa: E402

# The exact keys flinttrade-models reads; it rejects any other.
MANIFEST_KEYS = {"schema", "name", "kind", "onnx_sha256", "input", "output"}
PERPETUAL_KEYS = {"schema", "name", "kind", "perpetual_version", "model_sha256", "features", "labels", "training"}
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
    """A canonical SignalGenerator holding a small real Perpetual classifier."""
    from flinttrade_ai.perpetual_model import PerpetualClassifier
    from flinttrade_ai.signals import SignalGenerator, engineer_features

    features = engineer_features(_bars(240, seed))
    labels = [int(label) for label in np.random.default_rng(seed).integers(0, 3, size=len(features.values))]
    model = PerpetualClassifier.train(
        "signal_model", features.names, ("SELL", "HOLD", "BUY"), features.values, labels, budget=0.3, seed=seed
    )
    generator = SignalGenerator()
    generator._model = model
    generator._feature_names = list(features.names)
    return generator


def _signal_rows(seed: int = 5) -> list[list[float]]:
    from flinttrade_ai.signals import engineer_features

    return [list(row) for row in engineer_features(_bars(240, seed)).values[-20:]]


def _assert_perpetual_manifest(manifest_path: Path, model_path: Path, *, name: str, features: list[str]) -> dict:
    manifest = _read_manifest(manifest_path)
    assert set(manifest) == PERPETUAL_KEYS
    assert manifest["schema"] == model_export.PERPETUAL_MANIFEST_SCHEMA == 1
    assert manifest["name"] == name
    assert manifest["kind"] == "perpetual"
    assert manifest["features"] == features
    assert manifest["labels"] == ["SELL", "HOLD", "BUY"]
    assert set(manifest["training"]) == {"budget", "seed"}
    digest = manifest["model_sha256"]
    assert len(digest) == 64 and set(digest) <= set("0123456789abcdef")
    assert digest == hashlib.sha256(model_path.read_bytes()).hexdigest()
    return manifest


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


def test_signal_generator_save_writes_perpetual_copy_and_manifest(tmp_path: Path) -> None:
    from flinttrade_native import PerpetualModel

    from flinttrade_ai.signals import SignalGenerator

    generator = _signal_generator()
    joblib_path = tmp_path / "signal_model.joblib"
    generator.save(str(joblib_path))

    model_path = tmp_path / "signal_model.perpetual.json"
    manifest_path = tmp_path / "signal_model.manifest.json"
    assert joblib_path.is_file() and Path(f"{joblib_path}.sha256").is_file()
    assert generator.last_model_copy is not None and generator.last_model_copy.written
    assert generator.last_model_copy.model_path == model_path
    _assert_perpetual_manifest(manifest_path, model_path, name="signal_model", features=generator._feature_names)
    assert not (tmp_path / "signal_model.onnx").exists()
    assert _leftovers(tmp_path) == []

    # The copy is the saved model's own text: the Rust scorer loads it under
    # the manifest and scores like the joblib model.
    loaded = SignalGenerator()
    loaded.load(str(joblib_path))
    assert model_path.read_text(encoding="utf-8") == loaded._model.model_json
    rust = PerpetualModel(manifest_path.read_text(encoding="utf-8"), model_path.read_bytes())
    rows = [[value * 1.01 for value in row] for row in _signal_rows()]
    assert rust.score(rows) == loaded._model.predict(rows)


def test_a_perpetual_copy_under_another_name_keeps_its_pin(tmp_path: Path) -> None:
    generator = _signal_generator()
    generator.save(str(tmp_path / "nifty_signal_v3.joblib"))
    manifest = _assert_perpetual_manifest(
        tmp_path / "nifty_signal_v3.manifest.json",
        tmp_path / "nifty_signal_v3.perpetual.json",
        name="nifty_signal_v3",
        features=generator._feature_names,
    )
    assert manifest["model_sha256"] == generator._model.model_sha256


def test_a_perpetual_copy_replaces_a_stale_onnx_copy(tmp_path: Path) -> None:
    generator = _signal_generator()
    joblib_path = tmp_path / "signal_model.joblib"
    onnx_path, _manifest_path = _plant_stale_copy(joblib_path)
    generator.save(str(joblib_path))
    assert not onnx_path.exists()
    assert sorted(path.name for path in tmp_path.iterdir()) == [
        "signal_model.joblib",
        "signal_model.joblib.sha256",
        "signal_model.manifest.json",
        "signal_model.perpetual.json",
    ]


def test_the_perpetual_copy_is_reproducible(tmp_path: Path) -> None:
    first, second = tmp_path / "a", tmp_path / "b"
    first.mkdir()
    second.mkdir()
    _signal_generator().save(str(first / "signal_model.joblib"))
    _signal_generator().save(str(second / "signal_model.joblib"))
    for name in ("signal_model.perpetual.json", "signal_model.manifest.json"):
        assert (first / name).read_bytes() == (second / name).read_bytes()


def test_only_a_perpetual_classifier_gets_a_perpetual_copy(tmp_path: Path) -> None:
    result = model_export.export_perpetual(object(), tmp_path / "signal_model.joblib")
    assert not result.written
    assert "Perpetual classifier" in result.reason
    assert list(tmp_path.iterdir()) == []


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

    advisor = _trained_advisor()
    first, second = tmp_path / "a", tmp_path / "b"
    first.mkdir()
    second.mkdir()
    advisor.save(str(first / "advisor.joblib"))
    advisor.save(str(second / "advisor.joblib"))

    assert (first / "advisor.onnx").read_bytes() == (second / "advisor.onnx").read_bytes()
    assert (first / "advisor.manifest.json").read_bytes() == (second / "advisor.manifest.json").read_bytes()
    model = onnx.load(str(first / "advisor.onnx"))
    assert model.producer_name == "flinttrade"
    assert model.graph.name == "advisor"
    properties = {prop.key: prop.value for prop in model.metadata_props}
    assert properties["flinttrade.kind"] == "catboost"
    assert properties["flinttrade.exporter.catboost"] != "unknown"
    assert int(properties["flinttrade.rows_checked"]) > 0
    assert not any(node.op_type == "ZipMap" for node in model.graph.node)
    opsets = {opset.domain: opset.version for opset in model.opset_import}
    # The CatBoost graph uses only the ONNX-ML tree operators.
    assert opsets.get("", 0) <= model_export.ONNX_OPSET
    assert 0 < opsets["ai.onnx.ml"] <= model_export.ML_OPSET


def test_manifest_round_trips_through_the_rust_schema(tmp_path: Path) -> None:
    advisor = _trained_advisor()
    advisor.save(str(tmp_path / "advisor.joblib"))
    manifest_path = tmp_path / "advisor.manifest.json"
    manifest = _read_manifest(manifest_path)

    # Every value is one flinttrade-models accepts, and nothing else is present.
    assert manifest["kind"] in {"catboost", "random_forest"}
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
    assert model_export.perpetual_path("/w/models/signal_model.joblib") == Path("/w/models/signal_model.perpetual.json")
    assert model_export.perpetual_path(bundle).name == "signal_model_NSE_NIFTY_abcd.perpetual.json"


def _plant_stale_copy(joblib_path: Path) -> tuple[Path, Path]:
    onnx_path, manifest_path = model_export.onnx_paths(joblib_path)
    onnx_path.write_bytes(b"old model")
    manifest_path.write_text("{}", encoding="utf-8")
    return onnx_path, manifest_path


def _plant_stale_perpetual_copy(joblib_path: Path) -> tuple[Path, Path]:
    model_path = model_export.perpetual_path(joblib_path)
    _onnx_path, manifest_path = model_export.onnx_paths(joblib_path)
    model_path.write_bytes(b"old model")
    manifest_path.write_text("{}", encoding="utf-8")
    return model_path, manifest_path


def test_export_refuses_when_the_onnx_copy_disagrees(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    from flinttrade_ai.advisor import StockAdvisor

    real_scores = model_export._reference_scores

    def disagreeing_scores(model: Any, output: str, rows: Any) -> Any:
        return real_scores(model, output, rows) + 2e-5

    monkeypatch.setattr(model_export, "_reference_scores", disagreeing_scores)
    advisor = _trained_advisor()
    joblib_path = tmp_path / "advisor.joblib"
    onnx_path, manifest_path = _plant_stale_copy(joblib_path)

    advisor.save(str(joblib_path))

    result = advisor.last_onnx_export
    assert result is not None and not result.written
    assert "disagrees" in result.reason
    assert not onnx_path.exists() and not manifest_path.exists()
    assert _leftovers(tmp_path) == []
    # The joblib save itself stands and loads.
    loaded = StockAdvisor()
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
    from flinttrade_ai.signals import SignalGenerator

    def broken_export(*_args: Any, **_kwargs: Any) -> Any:
        raise RuntimeError("export broke")

    monkeypatch.setattr("flinttrade_ai.signals.export_perpetual", broken_export)
    generator = _signal_generator()
    joblib_path = tmp_path / "signal_model.joblib"
    model_path, manifest_path = _plant_stale_perpetual_copy(joblib_path)

    generator.save(str(joblib_path))

    assert generator.last_model_copy is not None and not generator.last_model_copy.written
    assert "export broke" in generator.last_model_copy.reason
    assert not model_path.exists() and not manifest_path.exists()
    sidecar = Path(f"{joblib_path}.sha256")
    assert sidecar.read_text(encoding="ascii") == hashlib.sha256(joblib_path.read_bytes()).hexdigest()
    loaded = SignalGenerator()
    loaded.load(str(joblib_path))
    assert loaded.is_trained


def test_a_perpetual_copy_that_would_not_load_is_not_written(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    generator = _signal_generator()
    joblib_path = tmp_path / "signal_model.joblib"
    model_path, manifest_path = _plant_stale_perpetual_copy(joblib_path)
    # A manifest that no longer pins the model text is refused in Rust.
    real_manifest = type(generator._model).manifest
    monkeypatch.setattr(
        type(generator._model),
        "manifest",
        property(lambda self: {**real_manifest.fget(self), "model_sha256": "0" * 64}),
    )

    generator.save(str(joblib_path))

    result = generator.last_model_copy
    assert result is not None and not result.written
    assert "SHA-256" in result.reason
    assert not model_path.exists() and not manifest_path.exists()
    assert joblib_path.is_file()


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
    advisor = _trained_advisor()
    advisor.save(str(tmp_path / "advisor.joblib"))
    result = advisor.last_onnx_export
    assert result is not None and not result.written
    assert "skl2onnx" in result.reason
    assert (tmp_path / "advisor.joblib").is_file()
    assert not (tmp_path / "advisor.onnx").exists()
    # The signal model's Perpetual copy needs none of the ONNX packages.
    generator = _signal_generator()
    generator.save(str(tmp_path / "signal_model.joblib"))
    assert generator.last_model_copy is not None and generator.last_model_copy.written


class _NotPerpetual:
    """A stand-in model that is not a Perpetual classifier."""

    def predict(self, rows: list[list[float]]) -> list[list[float]]:
        return [[0.2, 0.3, 0.5] for _ in rows]


def test_legacy_or_untrained_models_get_no_copy(tmp_path: Path) -> None:
    from flinttrade_ai.advisor import StockAdvisor
    from flinttrade_ai.signals import SignalGenerator

    generator = SignalGenerator()
    generator._model = _NotPerpetual()
    generator._feature_names = ["a", "b"]
    joblib_path = tmp_path / "signal_model.joblib"
    _plant_stale_copy(joblib_path)
    _plant_stale_perpetual_copy(joblib_path)
    generator.save(str(joblib_path))
    assert generator.last_model_copy is not None and not generator.last_model_copy.written
    assert not (tmp_path / "signal_model.onnx").exists()
    assert not (tmp_path / "signal_model.perpetual.json").exists()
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

    return FeatureSet(names=list(generator._feature_names), values=_signal_rows())


def test_adopted_signal_bundle_gets_a_perpetual_copy(tmp_path: Path) -> None:
    retrainer = _retrainer(tmp_path)
    generator = _signal_generator()
    retrainer._promote("NIFTY", "NSE_INDEX", generator, _baseline(generator))

    bundle = retrainer.model_path("NIFTY", "NSE_INDEX")
    assert bundle.is_file()
    model_path = model_export.perpetual_path(bundle)
    _onnx_path, manifest_path = model_export.onnx_paths(bundle)
    assert generator.last_model_copy is not None and generator.last_model_copy.written
    manifest = _assert_perpetual_manifest(
        manifest_path, model_path, name=bundle.stem, features=list(generator._feature_names)
    )
    # The copy pins the adopted model itself.
    assert manifest["model_sha256"] == generator._model.model_sha256
    # Only the published files are left: no copy beside a temporary file.
    names = sorted(path.name for path in tmp_path.iterdir())
    assert names == sorted([bundle.name, model_path.name, manifest_path.name])


def test_failed_export_leaves_the_adoption_intact(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    def broken_export(*_args: Any, **_kwargs: Any) -> Any:
        raise RuntimeError("export broke")

    monkeypatch.setattr("flinttrade_ai.signals.export_perpetual", broken_export)
    retrainer = _retrainer(tmp_path)
    bundle = retrainer.model_path("NIFTY", "NSE_INDEX")
    _plant_stale_perpetual_copy(bundle)
    generator = _signal_generator()

    retrainer._promote("NIFTY", "NSE_INDEX", generator, _baseline(generator))

    assert bundle.is_file()
    assert retrainer.get_generator("NIFTY", "NSE_INDEX") is generator
    assert generator.last_model_copy is not None and not generator.last_model_copy.written
    assert sorted(path.name for path in tmp_path.iterdir()) == [bundle.name]
