"""Python values as tagged JSON, for Rust reads that must see what Python saw.

A broker answer the gateway reads is a Python value. Most of it is plain JSON,
but not all: a float can be ``nan`` or ``inf``, an int can be too large for a
64-bit JSON number, a dict can have keys that are not text, and anything else
(a ``Decimal``, a tuple, a subclass of ``dict`` or ``str``) is a foreign object
whose own methods the reads never call. ``encode`` writes such a value as JSON
in which an object with the key ``"$py"`` is a tag:

- ``{"$py": "float", "value": "nan" | "inf" | "-inf", "id": n}``: a float
  that is not finite;
- ``{"$py": "int", "value": "<digits>"}``: an int outside the 64-bit range;
- ``{"$py": "int", "id": n}``: an int whose decimal text Python refuses to
  write (``sys.get_int_max_str_digits``);
- ``{"$py": "str", "id": n}``: text holding an unpaired surrogate, which
  UTF-8 cannot carry;
- ``{"$py": "dict", "items": [[key, value], ...]}``: a dict with a key that is
  not text, or whose keys are not in sorted order (a JSON object crosses into
  Rust as a sorted map, so this keeps the dict's order);
- ``{"$py": "foreign", "id": n}``: any other object, or a container nested too
  deep or holding itself.

A real dict key spelled ``$py`` followed by any number of ``$`` gains one more
``$``. ``id`` is the object's index in the list ``encode`` returns, so
``decode`` gives back the very object. The Rust side also answers
``{"$py": "str_of", "value": ...}``, Python's ``str()`` of a value it leaves
to Python (a list, a dict or a foreign object); ``decode`` writes that text.
"""

from __future__ import annotations

import json
import math
from itertools import pairwise
from typing import Any

TAG = "$py"

# serde_json reads at most 128 nested arrays and objects; a container deeper
# than this many JSON levels crosses as a foreign object.
_MAX_DEPTH = 120
_INT_MIN = -(2**63)
_INT_END = 2**64


def _escape_key(key: str) -> str:
    return key + "$" if key.startswith(TAG) and not key[len(TAG) :].strip("$") else key


def _unescape_key(key: str) -> str:
    if key.startswith(TAG) and len(key) > len(TAG) and not key[len(TAG) :].strip("$"):
        return key[:-1]
    return key


def _is_utf8(text: str) -> bool:
    try:
        text.encode("utf-8")
    except UnicodeEncodeError:
        return False
    return True


def _text_keys(value: dict[Any, Any]) -> bool:
    return all(type(key) is str and _is_utf8(key) for key in value)


def _sorted_keys(value: dict[Any, Any]) -> bool:
    """Whether a JSON object (a sorted map in Rust) keeps *value*'s key order."""
    keys = [_escape_key(key) for key in value]
    return all(first < second for first, second in pairwise(keys))


def encode(value: Any, objects: list[Any] | None = None) -> tuple[str, list[Any]]:
    """``(json_text, objects)`` for *value*; never calls the value's own methods.

    Pass ``objects`` from an earlier call to give the same objects the same ids.
    """
    objects = [] if objects is None else objects
    ids: dict[int, int] = {id(obj): index for index, obj in enumerate(objects)}

    def ref(obj: Any) -> int:
        key = id(obj)
        if key not in ids:
            ids[key] = len(objects)
            objects.append(obj)
        return ids[key]

    def enc(current: Any, depth: int, ancestors: frozenset[int]) -> Any:
        kind = type(current)
        if current is None or kind is bool:
            return current
        if kind is int:
            if _INT_MIN <= current < _INT_END:
                return current
            try:
                text = str(current)
            except ValueError:
                return {TAG: "int", "id": ref(current)}
            return {TAG: "int", "value": text}
        if kind is float:
            if math.isfinite(current):
                return current
            name = "nan" if current != current else ("inf" if current > 0 else "-inf")
            return {TAG: "float", "value": name, "id": ref(current)}
        if kind is str:
            return current if _is_utf8(current) else {TAG: "str", "id": ref(current)}
        if kind is list or kind is dict:
            plain = kind is list or (_text_keys(current) and _sorted_keys(current))
            cost = 1 if plain else 3
            if depth + cost > _MAX_DEPTH or id(current) in ancestors:
                return {TAG: "foreign", "id": ref(current)}
            inner = ancestors | {id(current)}
            if kind is list:
                return [enc(item, depth + 1, inner) for item in current]
            if plain:
                return {_escape_key(key): enc(item, depth + 1, inner) for key, item in current.items()}
            return {
                TAG: "dict",
                "items": [[enc(key, depth + 3, inner), enc(item, depth + 3, inner)] for key, item in current.items()],
            }
        return {TAG: "foreign", "id": ref(current)}

    tree = enc(value, 0, frozenset())
    return json.dumps(tree, ensure_ascii=False, allow_nan=False, separators=(",", ":")), objects


def decode(text: str, objects: list[Any]) -> Any:
    """The Python value for tagged JSON *text*, with ``objects`` from :func:`encode`."""

    def dec(node: Any) -> Any:
        if type(node) is list:
            return [dec(item) for item in node]
        if type(node) is not dict:
            return node
        if TAG not in node:
            return {_unescape_key(key): dec(item) for key, item in node.items()}
        tag = node[TAG]
        if "id" in node:
            return objects[node["id"]]
        if tag == "float":
            return float(node["value"])
        if tag == "int":
            return int(node["value"])
        if tag == "dict":
            return {dec(key): dec(item) for key, item in node["items"]}
        if tag == "str_of":
            return str(dec(node["value"]))
        raise ValueError(f"unknown tag {tag!r}")

    return dec(json.loads(text))
