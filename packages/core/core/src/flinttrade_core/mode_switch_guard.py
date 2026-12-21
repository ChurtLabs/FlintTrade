"""Who may change a session's trading mode.

A session's mode (Practice or Live) is the signed ``mode`` claim on that
session's own token. It changes in two places only: ``POST /v1/auth/mode``
(back to Practice) and ``POST /v1/auth/live`` (into Live, with the PIN and
the authenticator check). Both are for a person at a FlintTrade screen, the
desk or the terminal, holding the full session they signed in with.

:func:`screen_switch_refusal` runs first in both routes, before the body, the
PIN or the session is read, so a refused call changes nothing, revokes
nothing and spends no PIN attempt. It refuses:

- a request that carries the REST API key (``X-API-Key``): scripts,
  webhooks and strategies authenticate with the key, never with a screen;
- a request built inside the engine for automation: a Practice agent's
  order context, an independent run's execution binding or a protection
  principal. Those markers are placed only by in-process code, never from
  HTTP, and they are never present on a request from a screen.

The session itself is checked by each route as before: a full, unrevoked
session token, not a reset or setup token.
"""

from __future__ import annotations

import logging
from typing import Any

from flask import jsonify, request

logger = logging.getLogger("flinttrade.auth.mode_switch")

#: The refusal's code, for clients that branch on it.
SCREEN_ONLY_CODE = "mode_switch_screen_only"

#: The refusal, in words.
SCREEN_ONLY_MESSAGE = "The mode can be changed only from the FlintTrade screen you signed in on. Nothing was changed."

# Request markers that only in-process automation sets. A Practice agent
# places them on its own order requests; none comes from HTTP.
_AUTOMATION_MARKERS = (
    "flinttrade.execution_binding",
    "flinttrade.protection_principal",
    "flinttrade.practice_agent_guard",
)


def _automation_caller() -> str | None:
    """Name the automation behind this request, or ``None`` for a screen."""
    if request.headers.get("X-API-Key", "").strip():
        return "api_key"
    for marker in _AUTOMATION_MARKERS:
        if marker in request.environ:
            return "in_process"
    return None


def screen_switch_refusal(route_label: str) -> tuple[Any, int] | None:
    """Refuse a mode change that does not come from a person at a screen.

    Args:
        route_label: The route, for the log line.

    Returns:
        ``None`` when the caller may go on, or a 403 ``(response, status)``.
    """
    caller = _automation_caller()
    if caller is None:
        return None
    logger.warning("%s refused: the mode changes only from a screen (caller=%s)", route_label, caller)
    return jsonify({"status": "error", "code": SCREEN_ONLY_CODE, "message": SCREEN_ONLY_MESSAGE}), 403
