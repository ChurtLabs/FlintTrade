"""Record golden vectors for flinttrade-core's rules for AI-placed orders.

``flinttrade_core::ai_orders`` holds the policy an order from an AI agent
must pass before the five safety layers and the gate. Today's Python has one
agent that can place orders, ``flinttrade_ai.autonomous_agent``'s
``AutonomousTrader``, started by ``flinttrade_core.agent_routes``, and a
tool list for models (``flinttrade_ai.mcp_bridge``) that holds reads only.
This script drives that Python and writes
``crates/core/tests/vectors/ai_orders.json``:

    agent    how the agent's orders are placed today: its principal (actor
             type and id), intent source, the order it builds (strategy tag,
             order type, product, quantity), the workspace flag that turns
             it on and that flag's value when the workspace does not set it,
             and the defaults of its configuration
    tools    the tool list a model is given, and what happens when a model
             asks for an order tool or a caller tries to register one
    assess   ``AutonomousTrader._assess_risk`` on made-up states: the daily
             stop-loss (an absolute P&L), the per-symbol trade count and the
             position size, with the verdict and the reason

No order is sent, no model or broker is called, and the workspace is a
stand-in. The recorder only reads Python and may be run again at any time::

    python scripts/record_core_vectors/ai_orders.py
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import flinttrade_core.agent_routes as agent_routes
import flinttrade_core.workspace as workspace_module
from flinttrade_ai.autonomous_agent import AgentConfig, AutonomousTrader, MarketData, TradeSignal
from flinttrade_ai.mcp_bridge import TOOL_DEFINITIONS, MCPBridge

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "ai_orders.json"


class _EmptyWorkspace:
    """A workspace that sets nothing: every read gets its default."""

    def get(self, _key: str, default: Any = None) -> Any:
        return default


def _flag_default() -> bool:
    real = workspace_module.Workspace
    workspace_module.Workspace = _EmptyWorkspace  # type: ignore[misc,assignment]
    try:
        return agent_routes._agent_flag_enabled()
    finally:
        workspace_module.Workspace = real  # type: ignore[misc]


def _agent() -> dict[str, Any]:
    config = AgentConfig()
    trader = AutonomousTrader(llm_client=object(), broker_client=object(), config=AgentConfig(symbols=["RELIANCE"]))
    order = trader._build_market_order("RELIANCE", "BUY", config.max_position_size).model_dump(mode="json")
    return {
        "actor_type": "agent",
        "actor_id": agent_routes._AGENT_ACTOR_ID,
        "intent_source": None,
        "mode": agent_routes._MODE_LIVE,
        "flag": "ai.autonomous_agent.enabled",
        "flag_default": _flag_default(),
        "order": {key: order[key] for key in ("strategy", "pricetype", "product", "exchange", "quantity")},
        "config_defaults": {
            "symbols": config.symbols,
            "exchange": config.exchange,
            "product": config.product,
            "max_position_size": config.max_position_size,
            "daily_stop_loss": repr(config.daily_stop_loss),
            "max_trades_per_symbol": config.max_trades_per_symbol,
        },
    }


def _tools() -> dict[str, Any]:
    bridge = MCPBridge()
    asked = bridge.execute("buy RELIANCE 1 shares at 2500 limit")
    refused_registrations = {}
    for name in ("place_order", "modify_order", "cancel_order", "get_orders"):
        try:
            bridge.register_handler(name, lambda: None)
        except ValueError as exc:
            refused_registrations[name] = str(exc)
        else:  # pragma: no cover - the bridge holds reads only
            refused_registrations[name] = None
    return {
        "read": [tool["name"] for tool in TOOL_DEFINITIONS],
        "order_tool_asked": {
            "tool": asked.tool_name,
            "success": asked.success,
            "reason": asked.result["reason"],
            "order_outcome": asked.result["order_outcome"],
        },
        "registration_refused": refused_registrations,
    }


def _assess() -> list[dict[str, Any]]:
    cases: list[dict[str, Any]] = []
    for daily_stop_loss in (-10_000.0, -2_500.0):
        for daily_pnl in (0.0, 500.0, daily_stop_loss + 0.01, daily_stop_loss, daily_stop_loss - 0.01, -50_000.0):
            cases.append({"daily_stop_loss": daily_stop_loss, "daily_pnl": daily_pnl, "trade_count": 0})
    for max_trades in (1, 5):
        for count in range(max_trades + 2):
            cases.append({"max_trades_per_symbol": max_trades, "trade_count": count, "daily_pnl": 0.0})
    for size in (1, 3):
        cases.append({"max_position_size": size, "trade_count": 0, "daily_pnl": 0.0})

    out = []
    for case in cases:
        config = AgentConfig(
            symbols=["RELIANCE"],
            daily_stop_loss=case.get("daily_stop_loss", -10_000.0),
            max_trades_per_symbol=case.get("max_trades_per_symbol", 5),
            max_position_size=case.get("max_position_size", 1),
        )
        trader = AutonomousTrader(llm_client=object(), broker_client=object(), config=config)
        trader.state.daily_pnl = case["daily_pnl"]
        trader.state.trade_counts["RELIANCE"] = case["trade_count"]
        risk = trader._assess_risk(TradeSignal.BUY, MarketData(symbol="RELIANCE", ltp=2500.0))
        out.append(
            {
                "daily_stop_loss": repr(config.daily_stop_loss),
                "max_trades_per_symbol": config.max_trades_per_symbol,
                "max_position_size": config.max_position_size,
                "daily_pnl": repr(case["daily_pnl"]),
                "trade_count": case["trade_count"],
                "allowed": risk.allowed,
                "reason": risk.reason,
                "position_qty": risk.position_qty,
            }
        )
    return out


def main() -> None:
    vectors = {
        "source": "flinttrade_ai.autonomous_agent, flinttrade_ai.mcp_bridge, flinttrade_core.agent_routes",
        "agent": _agent(),
        "tools": _tools(),
        "assess": _assess(),
    }
    text = json.dumps(vectors, ensure_ascii=False, indent=1, allow_nan=False)
    OUT.write_text(text + "\n", encoding="utf-8")
    print(f"wrote {OUT.relative_to(ROOT)}: {len(vectors['assess'])} assessments")


if __name__ == "__main__":
    main()
