"""Perpetual models, trained and scored in Rust.

The signal model, the strategy selector and the strategy tuner train their
gradient-boosted classifiers with Perpetual through ``flinttrade-models``
(``flinttrade_native.perpetual_train``), in place of LightGBM. Perpetual needs
no hyper-parameter search: one ``budget`` (above 0, at most
:data:`MAX_BUDGET`) sets how hard it fits, and 0.5 is its suggested start.

A :class:`PerpetualClassifier` holds the model's JSON text and its manifest
(the features in the order the model reads them, the class labels, the budget
and seed, and the SHA-256 of the model text) and scores rows in Rust. Loading
one, from training, from a pickle or from files, goes through the Rust checks:
model text that does not hash to the manifest's digest, or does not fit its
features and labels, is refused before anything is scored.

Pickling keeps only the two texts, so a joblib file holding a classifier
needs no Rust types to read, and every unpickle checks the digest again.
"""

from __future__ import annotations

import hashlib
import json
from collections.abc import Sequence
from typing import Any

from flinttrade_native import PERPETUAL_MAX_BUDGET, PERPETUAL_VERSION, PerpetualModel, perpetual_train

#: The fitting budget the trainers use unless they are given one.
DEFAULT_BUDGET = 0.5
#: The largest budget Perpetual is given.
MAX_BUDGET = float(PERPETUAL_MAX_BUDGET)
#: The Perpetual release that trains and scores the models.
VERSION = PERPETUAL_VERSION
#: The training settings a caller may pass; any other is refused.
SETTINGS = frozenset({"budget", "seed", "iteration_limit", "timeout_seconds"})


class PerpetualClassifier:
    """A Perpetual classifier: its JSON text and manifest, checked and scored in Rust."""

    __slots__ = ("_manifest_json", "_model_json", "_native")

    def __init__(self, model_json: str, manifest_json: str) -> None:
        if not isinstance(model_json, str) or not isinstance(manifest_json, str):
            raise TypeError("a Perpetual model is its JSON text and its manifest's JSON text")
        self._native = PerpetualModel(manifest_json, model_json.encode("utf-8"))
        self._model_json = model_json
        self._manifest_json = manifest_json

    @classmethod
    def train(
        cls,
        name: str,
        features: Sequence[str],
        labels: Sequence[str],
        rows: Sequence[Sequence[float]],
        classes: Sequence[int],
        *,
        budget: float = DEFAULT_BUDGET,
        seed: int = 0,
        iteration_limit: int | None = None,
        timeout_seconds: float | None = None,
    ) -> PerpetualClassifier:
        """Train on ``rows`` (each in ``features`` order) labelled by ``classes``.

        ``classes`` gives each row's label as an index into ``labels``. The
        fit runs in Rust without the GIL.

        Raises:
            ValueError: For empty or repeated names, fewer than two labels, a
                row of the wrong width or with a value that is not finite, a
                class that is not an index into ``labels``, or a budget out of
                range.
        """
        model_json, manifest_json = perpetual_train(
            name,
            [str(feature) for feature in features],
            [str(label) for label in labels],
            [[float(value) for value in row] for row in rows],
            [_class_index(value) for value in classes],
            budget=float(budget),
            seed=int(seed),
            iteration_limit=iteration_limit,
            timeout_seconds=timeout_seconds,
        )
        return cls(model_json, manifest_json)

    @property
    def features(self) -> list[str]:
        """Feature names, in the order the model reads them."""
        return self._native.features

    @property
    def labels(self) -> list[str]:
        """Class labels, in the order of each row's probabilities."""
        return self._native.labels

    @property
    def model_sha256(self) -> str:
        """The SHA-256 of the model text, as the manifest pins it."""
        return self._native.model_sha256

    @property
    def budget(self) -> float:
        """The fitting budget the model was trained with."""
        return float(self._native.budget)

    @property
    def model_json(self) -> str:
        """The model's JSON text, the bytes the manifest pins."""
        return self._model_json

    @property
    def manifest_json(self) -> str:
        """The manifest's JSON text."""
        return self._manifest_json

    @property
    def manifest(self) -> dict[str, Any]:
        """The manifest as a dict."""
        return json.loads(self._manifest_json)

    def predict(self, rows: Sequence[Sequence[float]]) -> list[list[float]]:
        """One list of probabilities a row, in :attr:`labels` order; they add up to one."""
        return self._native.score([[float(value) for value in row] for row in rows])

    predict_proba = predict

    def feature_importance(self) -> list[float]:
        """Each feature's share of the total split gain, in :attr:`features` order."""
        return self._native.feature_importance()

    def __getstate__(self) -> dict[str, str]:
        return {"model_json": self._model_json, "manifest_json": self._manifest_json}

    def __setstate__(self, state: dict[str, str]) -> None:
        if not isinstance(state, dict) or set(state) != {"model_json", "manifest_json"}:
            raise ValueError("a pickled Perpetual model holds its model and manifest texts only")
        self.__init__(state["model_json"], state["manifest_json"])  # type: ignore[misc]

    def __repr__(self) -> str:
        return f"PerpetualClassifier(labels={self.labels!r}, model_sha256={self.model_sha256[:12]!r})"


def training_settings(settings: dict[str, Any]) -> dict[str, Any]:
    """The Perpetual settings in ``settings``; anything else is refused.

    Raises:
        ValueError: Naming the settings Perpetual does not take, such as a
            LightGBM ``num_leaves`` or ``learning_rate``.
    """
    unknown = sorted(set(settings) - SETTINGS)
    if unknown:
        raise ValueError(
            f"Perpetual takes {', '.join(sorted(SETTINGS))}; not {', '.join(unknown)}"
        )
    return dict(settings)


def model_digest(model_json: str) -> str:
    """The SHA-256 of a model's JSON text, as its manifest pins it."""
    return hashlib.sha256(model_json.encode("utf-8")).hexdigest()


def _class_index(value: Any) -> int:
    index = int(value)
    if index != value or index < 0:
        raise ValueError(f"{value!r} is not a class index")
    return index
