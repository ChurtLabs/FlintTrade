"""Historical interval choices derived from native adapter capabilities."""

from __future__ import annotations

import flinttrade_native

from flinttrade_gateway.brokers.native_factory import NATIVE_ADAPTER_SPECS


def _interval_choices() -> dict[str, list[str]]:
    # flinttrade-core spells the choices: intraday minutes sorted, whole
    # hours as "Nh", then the calendar codes lower-cased, each once.
    return {
        broker: flinttrade_native.history_interval_choices(
            list(spec.capabilities.historical_intraday_intervals_minutes),
            list(spec.capabilities.historical_calendar_intervals),
        )
        for broker, spec in NATIVE_ADAPTER_SPECS.items()
    }


SUPPORTED_INTERVALS_PER_BROKER = _interval_choices()
ALL_KNOWN_INTERVALS = frozenset(value for values in SUPPORTED_INTERVALS_PER_BROKER.values() for value in values)


def get_intervals(broker: str) -> list[str]:
    """Return only intervals declared by the native adapter; unknown brokers have none."""
    return list(SUPPORTED_INTERVALS_PER_BROKER.get(broker.strip().lower(), ()))


def is_supported(broker: str, interval: str) -> bool:
    """Check the native adapter's declared historical support."""
    return interval in get_intervals(broker)


def get_common_intervals(brokers: list[str]) -> list[str]:
    """Preserve the first adapter's ordering while intersecting every declaration."""
    return flinttrade_native.history_common_intervals([get_intervals(broker) for broker in brokers])


def list_brokers() -> list[str]:
    """List native adapters contributing historical capability facts."""
    return sorted(SUPPORTED_INTERVALS_PER_BROKER)
