"""Read-only lists and model-file checks for the desk's Evaluation window.

Synthetic stores, files and sessions only; nothing here trains, adopts or orders.
"""
from __future__ import annotations

import hashlib
import json
import os
import time
from datetime import UTC, datetime
from types import SimpleNamespace

import pytest
from flask import Flask
from flinttrade_backtest.base_strategy import BaseBacktestStrategy

from packages.core.core.tests.test_run_adoption_integration import composed as composed
from packages.core.core.tests.test_run_adoption_integration import desk as desk
from packages.core.core.tests.test_run_adoption_integration import mounted as mounted
from packages.core.core.tests.test_run_adoption_integration import qualify
from packages.core.core.tests.test_run_learning_remote import action
from packages.core.core.tests.test_service_tasks import NOW

pytestmark = pytest.mark.integration

LISTS = (
    "/api/v1/backtest/experiments",
    "/api/v1/backtest/adoptions",
    "/api/v1/backtest/evaluation/retraining",
    "/api/v1/backtest/evaluation/model-files",
    "/api/v1/backtest/evaluation/live-qualification",
)


def _token(scopes):
    from flinttrade_core import auth_routes

    return auth_routes._create_token("synthetic-operator", scopes=scopes)


@pytest.fixture
def guarded(monkeypatch, tmp_path):
    """The backtest blueprint behind the real model-control guard and session check."""
    from flinttrade_core import auth_routes, model_control_auth
    from flinttrade_core.auth_routes import verify_operator_session_token
    from flinttrade_core.auth_scopes import DEFAULT_SESSION_SCOPES
    from flinttrade_core.backtest_routes import backtest_bp

    monkeypatch.setenv("FLINTTRADE_WORKSPACE_DIR", str(tmp_path))
    monkeypatch.setattr(auth_routes, "_JWT_SECRET_KEY", "")
    app = Flask(__name__)
    app.config.update(TESTING=True, WORKSPACE_DIR=tmp_path)
    app.before_request(model_control_auth.guard_model_control)
    app.after_request(model_control_auth.model_control_no_store)
    app.register_blueprint(backtest_bp)
    with app.app_context():
        token = _token(DEFAULT_SESSION_SCOPES)
        actor = verify_operator_session_token(token).actor_ref
    return app, {"Authorization": "Bearer " + token}, actor


# --- auth -----------------------------------------------------------------


@pytest.mark.parametrize("path", LISTS)
def test_lists_refuse_without_the_operator_session_and_read_scope(guarded, path):
    app, headers, _actor = guarded
    client = app.test_client()
    for refused_headers in ({}, {"X-API-Key": "synthetic-key"}):
        refused = client.get(path, headers=refused_headers)
        assert refused.status_code == 403
        assert refused.json == {"status": "error", "code": "operator_session_required"}
        assert refused.headers["Cache-Control"] == "no-store"
    with app.app_context():
        unscoped = "Bearer " + _token(("admin.observability.read",))
    narrow = client.get(path, headers={"Authorization": unscoped})
    assert (narrow.status_code, narrow.json) == (403, {"status": "error", "code": "model_control_scope_required"})
    remote = client.get(path, headers=headers, environ_base={"REMOTE_ADDR": "192.0.2.20"})
    assert (remote.status_code, remote.json) == (403, {"status": "error", "code": "loopback_required"})
    cross = client.get(path, headers={**headers, "Origin": "http://192.0.2.20:9999"})
    assert (cross.status_code, cross.json) == (403, {"status": "error", "code": "origin_forbidden"})


@pytest.mark.parametrize("path", [p for p in LISTS if not p.endswith("/adoptions")])
def test_lists_take_no_writes(guarded, path):
    app, headers, _actor = guarded
    response = app.test_client().post(path, headers=headers, json={})
    assert (response.status_code, response.json) == (403, {"status": "error", "code": "operation_forbidden"})


def test_adoption_writes_keep_their_own_guard(guarded):
    app, headers, _actor = guarded
    app.config["MODEL_RUN_SERVICES"] = SimpleNamespace(authorise=lambda *a, **k: (_ for _ in ()).throw(
        AssertionError("a malformed adoption must be refused before authority is read")))
    response = app.test_client().post("/api/v1/backtest/adoptions", headers=headers, json={})
    assert (response.status_code, response.json) == (400, {"status": "error", "code": "invalid_model_control"})


@pytest.mark.parametrize("path", LISTS)
def test_lists_do_not_serve_without_the_guard(monkeypatch, tmp_path, path):
    from flinttrade_core.backtest_routes import backtest_bp

    app = Flask(__name__)
    app.config.update(TESTING=True, WORKSPACE_DIR=tmp_path,
                      ML_SIGNAL_RETRAINER=SimpleNamespace(get_history=lambda: []))
    app.register_blueprint(backtest_bp)
    response = app.test_client().get(path)
    assert response.status_code == 503
    assert response.json["status"] == "unavailable"


# --- paging ---------------------------------------------------------------


def test_page_args_default_clamp_and_refuse():
    from flinttrade_core.evaluation_reads import page_args

    assert page_args({}) == (20, 0)
    assert page_args({"limit": "500", "offset": "-3"}) == (100, 0)
    assert page_args({"limit": "0"}) == (1, 0)
    for bad, message in (({"limit": "ten"}, "limit must be an integer"),
                         ({"offset": "1.5"}, "offset must be an integer")):
        with pytest.raises(ValueError) as caught:
            page_args(bad)
        assert caught.value.args == (message,)


def test_money_is_a_plain_decimal_string():
    from flinttrade_core.evaluation_reads import money

    assert money(1_000_000.0) == "1000000.0"
    assert money(250000) == "250000"
    assert money(0.1) == "0.1"
    assert money(1e-7) == "0.0000001"
    assert money(float("nan")) is None
    assert money(True) is None
    assert money(None) is None


# --- experiments ----------------------------------------------------------


def _backtest_manifest(actor, run_id, symbol, capital):
    return {"schema_version": 1, "producer": "backtest", "role": "trading",
            "data": {"digest": "d", "source": "synthetic-test", "provenance_status": "unqualified_legacy"},
            "strategy": {"name": "EvidenceCandidate", "source_digest": "s"},
            "config": {"symbol": symbol, "exchange": "NSE", "interval": "5m", "start_date": "2026-01-05",
                       "end_date": "2026-01-09", "initial_capital": capital, "position_size_pct": 10.0},
            "model": "none", "skill": "none", "training_job": None, "evaluator": {"engine.py": "e"},
            "control_scope": {"actor": actor, "run_id": run_id}}


def test_experiment_list_keeps_only_readable_records_newest_first(guarded, tmp_path):
    from flinttrade_core.evaluation import EvaluationStore

    app, headers, actor = guarded
    store = EvaluationStore(tmp_path / "evidence.sqlite")
    ids = []
    for n in range(5):
        identity = store.create(_backtest_manifest(actor, f"run-{n}", f"SYM{n}", 1_000_000.0 + n / 10))
        ids.append(identity)
        trial = store.begin(identity)
        if n % 2 == 0:
            store.finish(trial, status="completed", evidence={"stage": "metrics", "qualified": False})
    other = store.create(_backtest_manifest("operator:someone-else", "run-x", "OTHER", 1.0))
    legacy = store.create({**_backtest_manifest(actor, "", "LEGACY", 1.0), "control_scope": None})
    seen = []

    def authorise_evaluation(who, operation, identity, *, experiment=False, suite=None):
        seen.append(identity)
        assert (who, operation, experiment) == (actor, "read", True)
        if identity == ids[1]:
            from flinttrade_core.model_control_auth import ModelControlDenied
            raise ModelControlDenied("model_operation_not_authorised")

    app.config.update(EVALUATION_STORE=store,
                      MODEL_RUN_SERVICES=SimpleNamespace(closed=False, authorise_evaluation=authorise_evaluation))
    client = app.test_client()
    response = client.get("/api/v1/backtest/experiments", headers=headers)
    assert response.status_code == 200, response.json
    assert response.headers["Cache-Control"] == "no-store"
    data = response.json["data"]
    assert [row["id"] for row in data["experiments"]] == [ids[4], ids[3], ids[2], ids[0]]
    assert (data["total"], data["limit"], data["offset"]) == (4, 20, 0)
    assert other not in seen and legacy not in seen, "records the read refuses anyway are not even checked"
    newest = data["experiments"][0]
    assert newest == {
        "id": ids[4], "producer": "backtest", "role": "trading", "strategy": "EvidenceCandidate", "model": "none",
        "run_id": "run-4", "symbol": "SYM4", "exchange": "NSE", "interval": "5m", "start_date": "2026-01-05",
        "end_date": "2026-01-09", "initial_capital": "1000000.4", "data_source": "synthetic-test",
        "data_manifest_id": None, "provenance_status": "unqualified_legacy", "trial_count": 1,
        "latest_trial": {"id": store.experiment(ids[4])["trials"][0], "status": "completed"},
    }
    assert data["experiments"][1]["latest_trial"]["status"] == "unknown"
    second = client.get("/api/v1/backtest/experiments?limit=2&offset=2", headers=headers).json["data"]
    assert [row["id"] for row in second["experiments"]] == [ids[2], ids[0]]
    assert (second["total"], second["limit"], second["offset"]) == (4, 2, 2)
    bad = client.get("/api/v1/backtest/experiments?limit=many", headers=headers)
    assert (bad.status_code, bad.json) == (400, {"status": "error", "message": "limit must be an integer"})


def test_experiment_list_applies_the_history_scope_check(guarded, tmp_path):
    from flinttrade_core.evaluation import EvaluationStore

    app, headers, actor = guarded
    store = EvaluationStore(tmp_path / "evidence.sqlite")
    snapshot = _backtest_manifest(actor, "run-a", "SCOPED", 100.0)
    snapshot["data"] = {"manifest_id": "a" * 64, "scope": {"tenant": "other"}, "source": "manifest"}
    hidden = store.create(snapshot)
    shown = store.create(_backtest_manifest(actor, "run-b", "PLAIN", 100.0))
    app.config.update(EVALUATION_STORE=store, MODEL_RUN_SERVICES=SimpleNamespace(
        closed=False, authorise_evaluation=lambda *a, **k: None))
    client = app.test_client()
    unavailable = client.get("/api/v1/backtest/experiments", headers=headers)
    assert unavailable.status_code == 503, "no trusted data scope is never read as an empty list"
    app.config["DATA_SCOPE_RESOLVER"] = lambda: (_ for _ in ()).throw(PermissionError())
    refused = client.get("/api/v1/backtest/experiments", headers=headers).json["data"]
    assert [row["id"] for row in refused["experiments"]] == [shown]
    assert hidden not in json.dumps(refused)


def test_experiment_list_refuses_closed_or_missing_services(guarded, tmp_path):
    app, headers, _actor = guarded
    client = app.test_client()
    assert client.get("/api/v1/backtest/experiments", headers=headers).status_code == 503
    app.config["MODEL_RUN_SERVICES"] = SimpleNamespace(closed=True)
    closed = client.get("/api/v1/backtest/experiments", headers=headers)
    assert (closed.status_code, closed.json) == (403, {"status": "error", "code": "model_services_closed"})
    app.config["MODEL_RUN_SERVICES"] = SimpleNamespace(closed=False)
    missing = client.get("/api/v1/backtest/experiments", headers=headers)
    assert (missing.status_code, missing.json["status"]) == (503, "unavailable")
    assert not list(tmp_path.glob("*.sqlite")), "a list never creates an evidence store"


# --- adoptions ------------------------------------------------------------


def test_adoption_list_filters_with_the_single_record_check(guarded):
    from flinttrade_core.model_control_auth import ModelControlDenied

    app, headers, actor = guarded
    records = {
        "adopt-new": {"id": "adopt-new", "status": "completed", "phase": "verified",
                      "request": {"run_id": "run-1", "role": "reasoning", "candidate": "trial-2",
                                  "expected_generation": 1, "kind": "adopt"}, "events": [{"bound": {}}]},
        "adopt-hidden": {"id": "adopt-hidden", "status": "refused", "request": {"run_id": "run-2"}},
        "adopt-old": {"id": "adopt-old", "status": "refused", "reason": "Stale run generation",
                      "request": {"run_id": "run-1", "role": "reasoning", "candidate": "trial-1",
                                  "expected_generation": 0, "kind": "adopt"}},
    }

    def authorise(who, kind, operation, *, identity, body):
        assert (who, kind, operation, body) == (actor, "adoption", "get", {})
        if identity == "adopt-hidden":
            raise ModelControlDenied("model_operation_not_authorised")
        return "run-1"

    owner = SimpleNamespace(closed=False, authorise=authorise,
                            adoption_ids=lambda: ["adopt-new", "adopt-hidden", "adopt-old"],
                            adoptions=SimpleNamespace(get=lambda identity: records[identity]))
    app.config["MODEL_RUN_SERVICES"] = owner
    response = app.test_client().get("/api/v1/backtest/adoptions?limit=5", headers=headers)
    assert response.status_code == 200, response.json
    data = response.json["data"]
    assert (data["total"], data["limit"], data["offset"]) == (2, 5, 0)
    assert data["adoptions"] == [
        {"id": "adopt-new", "run_id": "run-1", "role": "reasoning", "candidate": "trial-2", "kind": "adopt",
         "expected_generation": 1, "status": "completed", "phase": "verified", "reason": None},
        {"id": "adopt-old", "run_id": "run-1", "role": "reasoning", "candidate": "trial-1", "kind": "adopt",
         "expected_generation": 0, "status": "refused", "phase": None, "reason": "Stale run generation"},
    ]


def test_adoption_ids_never_create_the_adoption_database(tmp_path):
    from flinttrade_core.run_adoption import ModelRunServices

    owner = ModelRunServices(SimpleNamespace(config={}), tmp_path)
    assert owner.adoption_ids() == []
    assert not (tmp_path / "artifact-adoptions.sqlite").exists()
    owner.close()


# --- signal retraining ----------------------------------------------------


def test_retraining_history_is_newest_first_with_ist_times(guarded):
    from flinttrade_ai.signal_retraining import RetrainResult

    app, headers, _actor = guarded
    history = [
        RetrainResult(timestamp=datetime(2026, 12, 15, 10, 50 - n, tzinfo=UTC), symbol=f"SYM{n}", exchange="NSE",
                      train_accuracy=0.61234, test_accuracy=0.58765, accepted=n == 0, reason="synthetic",
                      duration_seconds=12.345, drift_detected=False, drift_score=0.01234)
        for n in range(3)
    ]
    app.config["ML_SIGNAL_RETRAINER"] = SimpleNamespace(get_history=lambda: list(history))
    client = app.test_client()
    response = client.get("/api/v1/backtest/evaluation/retraining?limit=2", headers=headers)
    assert response.status_code == 200, response.json
    data = response.json["data"]
    assert (data["total"], data["limit"], data["offset"]) == (3, 2, 0)
    first = data["attempts"][0]
    assert first == {"timestamp": "2026-12-15T16:20:00+05:30", "symbol": "SYM0", "exchange": "NSE",
                     "train_accuracy": 0.6123, "test_accuracy": 0.5877, "accepted": True, "reason": "synthetic",
                     "duration_seconds": 12.35, "drift_detected": False, "drift_score": 0.0123, "completed": True}
    assert [row["symbol"] for row in data["attempts"]] == ["SYM0", "SYM1"]
    rest = client.get("/api/v1/backtest/evaluation/retraining?offset=2", headers=headers).json["data"]
    assert [row["symbol"] for row in rest["attempts"]] == ["SYM2"]
    del app.config["ML_SIGNAL_RETRAINER"]
    missing = client.get("/api/v1/backtest/evaluation/retraining", headers=headers)
    assert (missing.status_code, missing.json["status"]) == (503, "unavailable")


# --- model files ----------------------------------------------------------


def _manifest(name, onnx_bytes, **change):
    value = {"schema": 1, "name": name, "kind": "catboost", "onnx_sha256": hashlib.sha256(onnx_bytes).hexdigest(),
             "input": {"name": "features", "dtype": "float32", "features": ["rsi", "atr", "volume_ratio"]},
             "output": {"probabilities": "probabilities", "labels": ["SELL", "HOLD", "BUY"]}}
    value.update(change)
    return json.dumps(value)


def _perpetual_manifest(stem, model_bytes, **change):
    value = {"schema": 1, "name": stem, "kind": "perpetual", "perpetual_version": "2.7.1",
             "model_sha256": hashlib.sha256(model_bytes).hexdigest(), "features": ["rsi", "atr", "volume_ratio"],
             "labels": ["SELL", "HOLD", "BUY"], "training": {"budget": 0.5, "seed": 0}}
    value.update(change)
    return json.dumps(value)


def test_model_files_report_the_onnx_copy_and_manifest_check(guarded, tmp_path):
    app, headers, _actor = guarded
    models = tmp_path / "models"
    models.mkdir()
    onnx = b"synthetic-onnx-bytes"
    perpetual = b"synthetic-perpetual-model"
    (models / "signal_model.joblib").write_bytes(b"synthetic-joblib")
    (models / "signal_model.perpetual.json").write_bytes(perpetual)
    (models / "signal_model.manifest.json").write_text(_perpetual_manifest("signal_model", perpetual))
    (models / "advisor.joblib").write_bytes(b"synthetic-joblib")
    (models / "advisor.onnx").write_bytes(b"changed-after-export")
    (models / "advisor.manifest.json").write_text(_manifest("advisor", onnx, kind="catboost"))
    bundle = "signal_model_NSE_SYM_" + "c" * 64
    (models / f"{bundle}.bundle").write_bytes(b"synthetic-bundle")
    (models / f"{bundle}.manifest.json").write_text("{not json")
    (models / "lonely.joblib").write_bytes(b"synthetic-joblib")
    (models / "renamed.joblib").write_bytes(b"synthetic-joblib")
    (models / "renamed.onnx").write_bytes(onnx)
    (models / "renamed.manifest.json").write_text(_manifest("other", onnx))
    (models / "signal_model.joblib.candidate.abc123.joblib").write_bytes(b"temporary")
    (models / ".hidden.joblib").write_bytes(b"temporary")
    (models / "notes.txt").write_text("not a model")
    os.symlink(models / "lonely.joblib", models / "linked.joblib")
    moment = datetime(2026, 12, 15, 3, 50, tzinfo=UTC).timestamp()
    os.utime(models / "signal_model.joblib", (moment, moment))
    before = {path.name: path.stat().st_mtime_ns for path in models.iterdir()}

    response = app.test_client().get("/api/v1/backtest/evaluation/model-files", headers=headers)
    assert response.status_code == 200, response.json
    data = response.json["data"]
    by_name = {row["name"]: row for row in data["models"]}
    assert list(by_name) == ["advisor.joblib", "lonely.joblib", "renamed.joblib", "signal_model.joblib",
                             f"{bundle}.bundle"]
    assert data["total"] == 5
    assert by_name["signal_model.joblib"] == {
        "name": "signal_model.joblib", "kind": "joblib", "modified_at": "2026-12-15T09:20:00+05:30", "onnx": False,
        "copy": "perpetual", "manifest": True, "manifest_check": "ok", "reason": None, "model_kind": "perpetual",
        "feature_count": 3, "labels": ["SELL", "HOLD", "BUY"]}
    assert (by_name["advisor.joblib"]["manifest_check"], by_name["advisor.joblib"]["reason"]) == (
        "invalid", "onnx_sha256_mismatch")
    assert (by_name["advisor.joblib"]["onnx"], by_name["advisor.joblib"]["copy"]) == (True, "onnx")
    assert (by_name[f"{bundle}.bundle"]["kind"], by_name[f"{bundle}.bundle"]["onnx"],
            by_name[f"{bundle}.bundle"]["reason"]) == ("bundle", False, "not_json")
    assert by_name["lonely.joblib"] | {"modified_at": None} == {
        "name": "lonely.joblib", "kind": "joblib", "modified_at": None, "onnx": False, "copy": None, "manifest": False,
        "manifest_check": "missing", "reason": None, "model_kind": None, "feature_count": None, "labels": None}
    assert by_name["renamed.joblib"]["reason"] == "name"
    assert str(tmp_path) not in response.get_data(as_text=True), "no workspace paths leave the engine"
    assert {path.name: path.stat().st_mtime_ns for path in models.iterdir()} == before, "the check writes nothing"


@pytest.mark.parametrize(("change", "reason"), [
    ({"schema": 2}, "schema"),
    ({"kind": "xgboost"}, "kind"),
    ({"input": {"name": "x", "dtype": "float32", "features": ["a"]}}, "input"),
    ({"input": {"name": "features", "dtype": "float32", "features": ["a", "a"]}}, "input"),
    ({"output": {"probabilities": "p", "labels": []}}, "output"),
    ({"onnx_sha256": "A" * 64}, "onnx_sha256"),
])
def test_model_file_manifest_contract(tmp_path, change, reason):
    from flinttrade_core.evaluation_reads import model_file_check

    onnx = b"synthetic-onnx-bytes"
    (tmp_path / "m.joblib").write_bytes(b"synthetic-joblib")
    (tmp_path / "m.onnx").write_bytes(onnx)
    (tmp_path / "m.manifest.json").write_text(_manifest("m", onnx, **change))
    check = model_file_check(tmp_path / "m.joblib")
    assert (check["manifest_check"], check["reason"]) == ("invalid", reason)


@pytest.mark.parametrize(("change", "reason"), [
    ({"schema": 2}, "schema"),
    ({"extra": True}, "schema"),
    ({"name": "other"}, "name"),
    ({"features": []}, "input"),
    ({"features": ["a", "a"]}, "input"),
    ({"labels": ["BUY"]}, "output"),
    ({"labels": ["BUY", "BUY"]}, "output"),
    ({"perpetual_version": ""}, "training"),
    ({"training": {"budget": 0, "seed": 0}}, "training"),
    ({"training": {"budget": 5.0, "seed": 0}}, "training"),
    ({"training": {"budget": True, "seed": 0}}, "training"),
    ({"training": {"budget": 0.5, "seed": -1}}, "training"),
    ({"training": {"budget": 0.5}}, "training"),
    ({"model_sha256": "A" * 64}, "model_sha256"),
    ({"model_sha256": "0" * 64}, "model_sha256_mismatch"),
])
def test_perpetual_manifest_contract(tmp_path, change, reason):
    from flinttrade_core.evaluation_reads import model_file_check

    model = b"synthetic-perpetual-model"
    (tmp_path / "m.joblib").write_bytes(b"synthetic-joblib")
    (tmp_path / "m.perpetual.json").write_bytes(model)
    (tmp_path / "m.manifest.json").write_text(_perpetual_manifest("m", model, **change))
    check = model_file_check(tmp_path / "m.joblib")
    assert (check["manifest_check"], check["reason"], check["copy"]) == ("invalid", reason, "perpetual")


def test_a_perpetual_manifest_without_its_copy_says_so(tmp_path):
    from flinttrade_core.evaluation_reads import model_file_check

    (tmp_path / "m.joblib").write_bytes(b"synthetic-joblib")
    (tmp_path / "m.manifest.json").write_text(_perpetual_manifest("m", b"gone"))
    check = model_file_check(tmp_path / "m.joblib")
    assert (check["manifest_check"], check["reason"], check["copy"], check["onnx"]) == (
        "invalid", "model_missing", None, False)


def test_a_lightgbm_onnx_manifest_is_no_longer_accepted(tmp_path):
    from flinttrade_core.evaluation_reads import model_file_check

    onnx = b"synthetic-onnx-bytes"
    (tmp_path / "m.joblib").write_bytes(b"synthetic-joblib")
    (tmp_path / "m.onnx").write_bytes(onnx)
    (tmp_path / "m.manifest.json").write_text(_manifest("m", onnx, kind="lightgbm"))
    check = model_file_check(tmp_path / "m.joblib")
    assert (check["manifest_check"], check["reason"]) == ("invalid", "kind")


def test_model_files_with_no_model_folder_is_an_empty_list(guarded):
    app, headers, _actor = guarded
    response = app.test_client().get("/api/v1/backtest/evaluation/model-files", headers=headers)
    assert response.status_code == 200
    assert response.json["data"] == {"models": [], "total": 0, "limit": 20, "offset": 0}
    assert not (app.config["WORKSPACE_DIR"] / "models").exists(), "the list never creates the folder"


# --- Live qualification ---------------------------------------------------


def test_live_qualification_reads_the_record_without_retiring_it(guarded):
    from flinttrade_core.laya_qualification import LayaQualificationOwner

    app, headers, _actor = guarded
    client = app.test_client()
    assert client.get("/api/v1/backtest/evaluation/live-qualification", headers=headers).status_code == 503
    owner = LayaQualificationOwner(app, gate=SimpleNamespace())
    app.config["LAYA_QUALIFICATION_OWNER"] = owner
    empty = client.get("/api/v1/backtest/evaluation/live-qualification", headers=headers)
    assert empty.status_code == 200
    assert empty.json["data"] == {"configured": False, "case_count": 0, "max_age_seconds": None, "record": None,
                                  "expired": None, "expires_at": None}
    cases = (("allow-1", "BUY", "synthetic reason", "allow"), ("deny-1", "SELL", "synthetic", "deny"))
    record = {"qualified": True, "observed_effects": ["allow", "deny"], "model_revision": "rev-1",
              "policy_revision": "p" * 64, "source_revision": "s" * 64, "config_revision": "c" * 64,
              "runtime_revision": "r", "case_ids": ["allow-1", "deny-1"]}
    owner._cases, owner._max_age = cases, 600.0
    owner._record, owner._binding, owner._expires = record, ("binding",), time.monotonic() + 300
    generation = owner._generation
    data = client.get("/api/v1/backtest/evaluation/live-qualification", headers=headers).json["data"]
    assert data["configured"] is True and data["case_count"] == 2 and data["max_age_seconds"] == 600.0
    assert data["record"] == {"model_revision": "rev-1", "policy_revision": "p" * 64, "source_revision": "s" * 64,
                              "config_revision": "c" * 64, "qualified": True, "case_count": 2}
    assert data["expired"] is False and data["expires_at"].endswith("+05:30")
    owner._expires = time.monotonic() - 1
    stale = client.get("/api/v1/backtest/evaluation/live-qualification", headers=headers).json["data"]
    assert stale["expired"] is True and stale["expires_at"] is None
    assert owner._record is record and owner._generation == generation, "a read never retires evidence"


# --- through the normal factory -------------------------------------------


class Candidate(BaseBacktestStrategy):
    def on_bar(self, bar):
        return None


@pytest.mark.usefixtures("owned_flask_apps")
def test_normal_factory_lists_follow_run_access(monkeypatch, tmp_path, composed):
    from flinttrade_backtest.data_connector import DataConnector, DataResult
    from flinttrade_backtest.strategies import STRATEGY_REGISTRY
    from flinttrade_core.evaluation import EvaluationStore

    owner, supervisor, app, client, _store, calls, headers, _desk = composed
    run_id = supervisor.run.run_id
    configuration = f"/v1/model-runs/{run_id}/configuration"
    action(client, headers, configuration, "access", {"operations": ["evaluation.read"],
           "valid_until": NOW.timestamp() + 3600, "evidence": "explicit-synthetic-evaluation-read"})
    monkeypatch.setitem(STRATEGY_REGISTRY, "ListCandidate", Candidate)
    monkeypatch.setattr(DataConnector, "load", lambda *a, **kw: DataResult(
        bars=[{"timestamp": "2026-01-05", "open": 100, "high": 101, "low": 99, "close": 100, "volume": 1}],
        source="synthetic-test"))
    app.config["EVALUATION_STORE"] = EvaluationStore(tmp_path / "evidence.db")
    body = {"strategy": "ListCandidate", "symbol": "TEST", "interval": "1d", "run_id": run_id}
    runs = [client.post("/api/v1/backtest/run", json=body, headers=headers) for _ in range(2)]
    assert [run.status_code for run in runs] == [200, 200]
    unscoped = client.post("/api/v1/backtest/run", json={k: v for k, v in body.items() if k != "run_id"},
                           headers=headers)
    assert unscoped.status_code == 200

    listed = client.get("/api/v1/backtest/experiments", headers=headers)
    assert listed.status_code == 200, listed.json
    rows = listed.json["data"]["experiments"]
    assert [row["id"] for row in rows] == [runs[1].headers["X-Experiment-Id"], runs[0].headers["X-Experiment-Id"]]
    assert all(row["run_id"] == run_id and row["latest_trial"]["status"] == "completed" for row in rows)
    for row in rows:
        single = client.get(f"/api/v1/backtest/experiments/{row['id']}", headers=headers)
        assert single.status_code == 200, "a listed record is one the single read serves"
    unscoped_single = client.get(f"/api/v1/backtest/experiments/{unscoped.headers['X-Experiment-Id']}",
                                 headers=headers)
    assert unscoped_single.status_code != 200, "an unlisted record is one the single read refuses"

    action(client, headers, configuration, "access", {"operations": [],
           "valid_until": NOW.timestamp() + 3600, "evidence": "explicit-synthetic-read-revocation"}, revision=1)
    revoked = client.get("/api/v1/backtest/experiments", headers=headers)
    assert revoked.status_code == 200 and revoked.json["data"]["experiments"] == []
    assert calls == [], "lists dispatch no provider work"


@pytest.mark.usefixtures("owned_flask_apps")
def test_normal_factory_adoption_list_follows_run_access(composed):
    owner, supervisor, app, client, _store, calls, headers, desk = composed
    empty = client.get("/api/v1/backtest/adoptions", headers=headers)
    assert empty.status_code == 200 and empty.json["data"]["adoptions"] == []
    trial, run_id = qualify(composed)
    adopted = client.post("/api/v1/backtest/adoptions", headers=headers,
                          json={"request_id": "adopt-list", "run_id": run_id, "role": "reasoning",
                                "candidate": trial, "expected_generation": 0})
    assert adopted.status_code == 202, adopted.json
    dispatched = len(calls)
    listed = client.get("/api/v1/backtest/adoptions", headers=headers)
    assert listed.status_code == 200, listed.json
    assert listed.json["data"]["adoptions"] == [{
        "id": "adopt-list", "run_id": run_id, "role": "reasoning", "candidate": trial, "kind": "adopt",
        "expected_generation": 0, "status": "completed", "phase": "verified", "reason": None}]
    assert client.get("/api/v1/backtest/adoptions", headers={"X-API-Key": "synthetic-key"}).status_code == 403
    owner.configure_access(run_id, actor=desk.owner, operations=["adoption.adopt"],
                           valid_until=NOW.timestamp() + 3600, evidence="synthetic-read-revocation",
                           expected_revision=1)
    revoked = client.get("/api/v1/backtest/adoptions", headers=headers)
    assert revoked.status_code == 200 and revoked.json["data"]["adoptions"] == []
    assert len(calls) == dispatched, "a list never stages or serves a model"
