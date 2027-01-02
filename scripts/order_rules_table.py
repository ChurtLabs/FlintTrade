"""Print the order rules as a markdown table, or check a docs page against it.

Usage:
    python3 scripts/order_rules_table.py
    python3 scripts/order_rules_table.py --check docs/BROKER_AND_EXCHANGE_RULES.md

The table is made from crates/core/data/orders/order_rules.json. ``--check``
exits 1 when the page does not hold the current table.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any

RULES = Path(__file__).resolve().parents[1] / "crates/core/data/orders/order_rules.json"
BROKERS = {
    "dhan": "Dhan",
    "groww": "Groww",
    "indmoney": "INDmoney",
    "kotakneo": "Kotak Neo",
    "practice": "Practice",
    "upstox": "Upstox",
    "zerodha": "Zerodha",
}
LEVELS = {"block": "Blocks", "warn": "Warns", "info": "Info"}
INSTRUMENTS = {"all": "all instruments", "derivative": "futures and options", "equity": "shares"}


def scope_label(scope: dict[str, Any]) -> str:
    """Where a rule applies, in words."""
    exchange, broker, instrument = scope["exchange"], scope["broker"], scope["instrument"]
    parts = [
        "all exchanges" if exchange == "all" else exchange,
        "all brokers" if broker == "all" else BROKERS.get(broker, broker),
        INSTRUMENTS.get(instrument, f"{instrument}s"),
    ]
    if "all" not in scope["order_types"]:
        parts.append(", ".join(scope["order_types"]))
    if unless := scope.get("unless_broker"):
        parts.append("not " + ", ".join(BROKERS.get(name, name) for name in unless))
    if names := scope.get("underlying"):
        parts.append(", ".join(name.upper() for name in names))
    if product := scope.get("product"):
        parts.append(product.upper())
    if (expiry := scope.get("expiry_day")) is not None:
        parts.append("expiry day" if expiry else "not expiry day")
    return " · ".join(parts)


def rules_markdown() -> str:
    """Every rule: id, level, scope, dates, description and message."""
    lines = [
        "| Rule id | Level | Scope | Effective from | Description | Message |",
        "|---|---|---|---|---|---|",
    ]
    for rule in json.loads(RULES.read_text(encoding="utf-8"))["rules"]:
        message = rule["message"]
        for name, value in (rule.get("parameters") or {}).items():
            message = message.replace("{" + name + "}", str(value))
        dates = rule["effective_from"]
        if until := rule.get("effective_to"):
            dates += f" to {until}"
        cells = [
            f"`{rule['id']}`",
            LEVELS[rule["level"]],
            scope_label(rule["scope"]),
            dates,
            rule["description"].replace("|", "\\|"),
            message.replace("|", "\\|"),
        ]
        lines.append(f"| {' | '.join(cells)} |")
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", type=Path, help="docs page that must hold the table")
    page = parser.parse_args(argv).check
    table = rules_markdown()
    if page is None:
        sys.stdout.write(table)
        return 0
    if table not in page.read_text(encoding="utf-8"):
        print(f"{page} is out of date; run scripts/order_rules_table.py and paste its table", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
