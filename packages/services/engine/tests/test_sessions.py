"""The session rules as the Python callers see them (flinttrade_engine.sessions).

The rules are flinttrade-core's (``flinttrade_native``); these tests keep the
behaviour the callers rely on: standard and special-session hours, Muhurat,
the NSE cash phases and the dated F&O closes.
"""

from __future__ import annotations

import re
from datetime import date, datetime, time, timedelta, timezone
from pathlib import Path

import flinttrade_native
import pytest

from flinttrade_engine.sessions import (
    contract_close as derivative_contract_close,
    market_hours as get_market_hours,
    session_exchanges,
    special_session,
    standard_hours,
    upcoming_sessions,
)

_IST = timezone(timedelta(hours=5, minutes=30))
_TODAY = date(2026, 12, 8)


def get_standard_hours(exchange: str, on: date = _TODAY) -> tuple[time, time]:
    return standard_hours(exchange, on)


def is_special_session(on: date, exchange: str | None = None):  # noqa: ANN201
    return special_session(on, exchange)


def list_upcoming_sessions(from_date: date, limit: int = 10):  # noqa: ANN201
    return upcoming_sessions(from_date, limit)


def nse_cash_phase(minutes: int, on: date) -> str:
    return flinttrade_native.session_nse_cash_phase(minutes, on.isoformat())


def muhurat_equity_phase(minutes: int) -> str:
    return flinttrade_native.session_muhurat_equity_phase(minutes)


#: The built-in 8 Nov 2026 sessions, as a caller supplies them.
SPECIAL_SESSIONS = [
    (on, open_t, close_t, exchanges, pre_open)
    for on, _kind, open_t, close_t, exchanges, pre_open in flinttrade_native.session_upcoming("2026-11-08", 3)
]


def fo_session_state(at: datetime, sessions, exchange: str = "NFO") -> str:  # noqa: ANN001
    return flinttrade_native.session_fo_state(at.isoformat(), sessions, exchange)


def muhurat_amo_note(at: datetime, sessions, exchange: str = "NFO"):  # noqa: ANN001, ANN201
    return flinttrade_native.session_muhurat_amo_note(at.isoformat(), sessions, exchange)


def muhurat_funds_note(at: datetime, sessions, exchange: str = "NFO") -> bool:  # noqa: ANN001
    return flinttrade_native.session_muhurat_funds_note(at.isoformat(), sessions, exchange)


def _hm(hour: int, minute: int) -> int:
    return hour * 60 + minute


# ---------------------------------------------------------------------------
# Standard hours
# ---------------------------------------------------------------------------


class TestStandardHours:
    def test_nse_hours(self) -> None:
        open_t, close_t = get_standard_hours("NSE")
        assert open_t == time(9, 15)
        assert close_t == time(15, 30)

    def test_mcx_hours(self) -> None:
        assert get_standard_hours("MCX") == (time(9, 0), time(23, 55))
        # US daylight saving is back on.
        assert get_standard_hours("MCX", date(2027, 3, 15)) == (time(9, 0), time(23, 30))

    def test_cds_hours(self) -> None:
        open_t, close_t = get_standard_hours("CDS")
        assert open_t == time(9, 0)
        assert close_t == time(17, 0)

    def test_all_exchanges_present(self) -> None:
        # Keep this list in lock-step with the session rules so any future
        # addition trips the assertion.
        expected = {
            "NSE",
            "BSE",
            "NFO",
            "BFO",
            "CDS",
            "BCD",
            "MCX",
            "NCDEX",
            "NCO",
            "NSE_INDEX",
            "BSE_INDEX",
            "MCX_INDEX",
            "GLOBAL_INDEX",
        }
        assert set(session_exchanges()) == expected

    def test_unknown_exchange_raises(self) -> None:
        with pytest.raises(ValueError, match="exchange"):
            get_standard_hours("INVALID")

    @pytest.mark.parametrize("exchange", ["NFO", "BFO"])
    @pytest.mark.parametrize(
        ("on", "close"),
        [
            (date(2026, 8, 2), time(15, 30)),
            (date(2026, 8, 3), time(15, 40)),
            (date(2026, 12, 6), time(15, 40)),
            (date(2026, 12, 7), time(15, 45)),
        ],
    )
    def test_fno_standard_hours_follow_the_session_date(self, exchange: str, on: date, close: time) -> None:
        assert get_standard_hours(exchange, on) == (time(9, 15), close)


class TestNseCashPhase:
    def test_phase_boundaries(self) -> None:
        # 3 Aug 2026 is the explicit pre-revision clock. Omitting the date is not allowed.
        on = date(2026, 8, 3)
        assert nse_cash_phase(10 * 60, on) == "continuous"
        assert nse_cash_phase(15 * 60 + 14, on) == "continuous"
        assert nse_cash_phase(15 * 60 + 15, on) == "cas"
        assert nse_cash_phase(15 * 60 + 30, on) == "cas"
        assert nse_cash_phase(15 * 60 + 35, on) == "matching"
        assert nse_cash_phase(15 * 60 + 50, on) == "post-close"
        assert nse_cash_phase(16 * 60, on) == "closed"

    def test_cas_is_not_closed_or_continuous(self) -> None:
        on = date(2026, 8, 3)
        assert nse_cash_phase(15 * 60 + 20, on) == "cas"
        assert nse_cash_phase(15 * 60 + 20, on) != "closed"
        assert nse_cash_phase(15 * 60 + 20, on) != "continuous"

    def test_phase_requires_the_session_date(self) -> None:
        with pytest.raises(TypeError):
            flinttrade_native.session_nse_cash_phase(15 * 60 + 20)  # type: ignore[call-arg]


# ---------------------------------------------------------------------------
# is_special_session
# ---------------------------------------------------------------------------


class TestIsSpecialSession:
    def test_muhurat_2025_detected(self) -> None:
        session = is_special_session(date(2025, 10, 20))
        assert session is not None
        assert session.kind == "muhurat"
        assert session.open_time == time(18, 15)
        assert session.close_time == time(19, 15)

    def test_muhurat_2026_detected(self) -> None:
        session = is_special_session(date(2026, 11, 8))
        assert session is not None
        assert session.session_date.year == 2026
        assert session.open_time == time(14, 20)
        assert session.close_time == time(15, 40)
        assert session.pre_open_time == time(14, 5)
        assert "NFO" in session.exchanges
        assert "NSE" not in session.exchanges
        assert "CDS" not in session.exchanges
        assert "MCX" not in session.exchanges
        equity = is_special_session(date(2026, 11, 8), exchange="NSE")
        assert equity is not None
        assert equity.close_time == time(15, 30)
        assert "NSE_INDEX" in equity.exchanges
        currency = is_special_session(date(2026, 11, 8), exchange="CDS")
        commodity = is_special_session(date(2026, 11, 8), exchange="MCX")
        assert currency is not None and currency.close_time == time(15, 30)
        assert commodity is not None and commodity.close_time == time(15, 30)

    def test_muhurat_2027_detected(self) -> None:
        session = is_special_session(date(2027, 10, 29))
        assert session is not None
        assert session.kind == "muhurat"
        assert session.session_date.year == 2027

    def test_normal_day_returns_none(self) -> None:
        assert is_special_session(date(2025, 6, 15)) is None

    def test_exchange_filter_nse(self) -> None:
        session = is_special_session(date(2025, 10, 20), exchange="NSE")
        assert session is not None

    def test_exchange_filter_mcx_returns_none(self) -> None:
        """MCX does not participate in Muhurat Trading."""
        session = is_special_session(date(2025, 10, 20), exchange="MCX")
        assert session is None


# ---------------------------------------------------------------------------
# get_market_hours
# ---------------------------------------------------------------------------


class TestGetMarketHours:
    def test_normal_day_nse(self) -> None:
        open_t, close_t = get_market_hours("NSE", date(2025, 6, 15))
        assert open_t == time(9, 15)
        assert close_t == time(15, 30)

    def test_muhurat_day_nse(self) -> None:
        open_t, close_t = get_market_hours("NSE", date(2025, 10, 20))
        assert open_t == time(18, 15)
        assert close_t == time(19, 15)

    def test_muhurat_day_mcx_uses_standard(self) -> None:
        """MCX should use standard hours even on Muhurat day."""
        open_t, close_t = get_market_hours("MCX", date(2025, 10, 20))
        assert open_t == time(9, 0)
        assert close_t == time(23, 30)

    def test_unknown_exchange_raises(self) -> None:
        with pytest.raises(ValueError):
            get_market_hours("UNKNOWN", date(2025, 6, 15))

    def test_bse_on_muhurat(self) -> None:
        open_t, close_t = get_market_hours("BSE", date(2025, 10, 20))
        assert open_t == time(18, 15)

    def test_nfo_on_muhurat(self) -> None:
        open_t, close_t = get_market_hours("NFO", date(2025, 10, 20))
        assert open_t == time(18, 15)

    def test_nfo_muhurat_2026_uses_the_afternoon_window(self) -> None:
        open_t, close_t = get_market_hours("NFO", date(2026, 11, 8))
        assert open_t == time(14, 20)
        assert close_t == time(15, 40)

    def test_equity_muhurat_2026_uses_the_non_cas_close(self) -> None:
        for exchange in ("NSE", "BSE", "NSE_INDEX", "BSE_INDEX"):
            open_t, close_t = get_market_hours(exchange, date(2026, 11, 8))
            assert open_t == time(14, 20)
            assert close_t == time(15, 30)

    def test_currency_and_commodity_muhurat_2026(self) -> None:
        for exchange in ("CDS", "MCX"):
            open_t, close_t = get_market_hours(exchange, date(2026, 11, 8))
            assert open_t == time(14, 20)
            assert close_t == time(15, 30)


# ---------------------------------------------------------------------------
# list_upcoming_sessions
# ---------------------------------------------------------------------------


class TestListUpcomingSessions:
    def test_returns_sorted_list(self) -> None:
        sessions = list_upcoming_sessions(from_date=date(2025, 1, 1))
        assert len(sessions) >= 1
        dates = [s.session_date for s in sessions]
        assert dates == sorted(dates)

    def test_respects_limit(self) -> None:
        sessions = list_upcoming_sessions(from_date=date(2025, 1, 1), limit=1)
        assert len(sessions) <= 1

    def test_filters_past_dates(self) -> None:
        sessions = list_upcoming_sessions(from_date=date(2028, 1, 1))
        for s in sessions:
            assert s.session_date >= date(2028, 1, 1)

    def test_from_far_future_returns_empty(self) -> None:
        sessions = list_upcoming_sessions(from_date=date(2050, 1, 1))
        assert sessions == []


def _at(hour: int, minute: int) -> datetime:
    return datetime(2026, 11, 8, hour, minute, tzinfo=_IST)


class TestMuhurat2026Window:
    def test_open_during_the_fo_window(self) -> None:
        assert fo_session_state(_at(14, 20), SPECIAL_SESSIONS, "NFO") == "open"
        assert fo_session_state(_at(15, 0), SPECIAL_SESSIONS, "NFO") == "open"
        assert fo_session_state(_at(15, 40), SPECIAL_SESSIONS, "NFO") == "open"
        assert fo_session_state(_at(15, 0), SPECIAL_SESSIONS, "NSE") == "open"
        assert fo_session_state(_at(15, 30), SPECIAL_SESSIONS, "NSE") == "open"
        assert fo_session_state(_at(15, 40), SPECIAL_SESSIONS, "NSE") == "closed"
        assert fo_session_state(_at(15, 0), SPECIAL_SESSIONS, "CDS") == "open"
        assert fo_session_state(_at(15, 0), SPECIAL_SESSIONS, "MCX") == "open"
        assert fo_session_state(_at(15, 31), SPECIAL_SESSIONS, "CDS") == "closed"
        assert fo_session_state(_at(15, 31), SPECIAL_SESSIONS, "MCX") == "closed"

    def test_equity_phase_follows_the_bulletin(self) -> None:
        assert muhurat_equity_phase(14 * 60 + 20) == "continuous"
        assert muhurat_equity_phase(15 * 60 + 14) == "continuous"
        assert muhurat_equity_phase(15 * 60 + 16) == "non-cas"
        assert muhurat_equity_phase(15 * 60 + 20) == "cas"
        assert muhurat_equity_phase(15 * 60 + 35) == "cas"
        assert muhurat_equity_phase(15 * 60 + 36) == "closed"
        assert muhurat_equity_phase(15 * 60 + 40) == "closed"

    def test_closed_outside_the_fo_window_on_that_sunday(self) -> None:
        assert date(2026, 11, 8).weekday() == 6
        assert fo_session_state(_at(10, 0), SPECIAL_SESSIONS, "NFO") == "closed"
        assert fo_session_state(_at(14, 10), SPECIAL_SESSIONS, "NFO") == "closed"
        assert fo_session_state(_at(14, 19), SPECIAL_SESSIONS, "NFO") == "closed"
        assert fo_session_state(_at(15, 41), SPECIAL_SESSIONS, "NFO") == "closed"
        assert fo_session_state(_at(18, 30), SPECIAL_SESSIONS, "NFO") == "closed"

    def test_missing_special_session_data_fails_closed(self) -> None:
        assert fo_session_state(_at(15, 0), None, "NFO") == "absent"
        assert fo_session_state(_at(15, 0), [], "NFO") == "absent"
        assert muhurat_amo_note(_at(14, 0), []) is None
        assert muhurat_funds_note(_at(15, 0), []) is False

    def test_amo_and_funds_notes_follow_the_window(self) -> None:
        # (stage, open, pre-open, equity cut-off, F&O pre-open cut-off, F&O normal cut-off)
        cutoffs = (_hm(14, 20), _hm(14, 5), _hm(14, 3), _hm(14, 2), _hm(14, 16))
        assert muhurat_amo_note(_at(14, 0), SPECIAL_SESSIONS) == ("collecting", *cutoffs)
        assert muhurat_amo_note(_at(14, 2), SPECIAL_SESSIONS) == ("collecting", *cutoffs)
        assert muhurat_amo_note(_at(14, 3), SPECIAL_SESSIONS) == ("fo_pre_open_closed", *cutoffs)
        assert muhurat_amo_note(_at(14, 10), SPECIAL_SESSIONS) == ("equity_closed", *cutoffs)
        assert muhurat_amo_note(_at(14, 17), SPECIAL_SESSIONS) == ("closed", *cutoffs)

        assert muhurat_amo_note(_at(15, 0), SPECIAL_SESSIONS) is None
        assert muhurat_amo_note(_at(16, 0), SPECIAL_SESSIONS) is None

        assert muhurat_funds_note(_at(15, 0), SPECIAL_SESSIONS) is True
        assert muhurat_funds_note(_at(14, 0), SPECIAL_SESSIONS) is False
        assert muhurat_funds_note(_at(15, 41), SPECIAL_SESSIONS) is False


# ---------------------------------------------------------------------------
# Schedule from 7 Dec 2026 (NSE/CMTR/77355, NSE/FAOP/77356)
# ---------------------------------------------------------------------------


class TestCasRevisionBoundary:
    def test_dec_6_keeps_the_current_cash_phases(self) -> None:
        on = date(2026, 12, 6)
        assert nse_cash_phase(15 * 60 + 14, on=on) == "continuous"
        assert nse_cash_phase(15 * 60 + 15, on=on) == "cas"
        assert nse_cash_phase(15 * 60 + 34, on=on) == "cas"
        assert nse_cash_phase(15 * 60 + 35, on=on) == "matching"
        assert nse_cash_phase(15 * 60 + 49, on=on) == "matching"
        assert nse_cash_phase(15 * 60 + 50, on=on) == "post-close"

    def test_dec_7_uses_the_revised_cash_phases(self) -> None:
        on = date(2026, 12, 7)
        assert nse_cash_phase(15 * 60 + 29, on=on) == "continuous"
        # The first closing-auction minute is the reference-price minute.
        assert nse_cash_phase(15 * 60 + 30, on=on) == "cas-reference"
        assert nse_cash_phase(15 * 60 + 31, on=on) == "cas"
        assert nse_cash_phase(15 * 60 + 39, on=on) == "cas"
        assert nse_cash_phase(15 * 60 + 40, on=on) == "matching"
        assert nse_cash_phase(15 * 60 + 44, on=on) == "matching"
        assert nse_cash_phase(15 * 60 + 45, on=on) == "transition"
        assert nse_cash_phase(15 * 60 + 49, on=on) == "transition"
        assert nse_cash_phase(15 * 60 + 50, on=on) == "post-close"
        assert nse_cash_phase(16 * 60, on=on) == "closed"

    def test_revision_vectors_match_the_rust_session_clock(self) -> None:
        """The session rules and the tick clock share one revision table.

        The tick clock has no reference-price minute, so it reads the
        session rules' ``cas-reference`` as ``cas``.
        """
        vectors = (
            (15 * 60 + 20, date(2026, 12, 6), "cas"),
            (15 * 60 + 20, date(2026, 12, 7), "continuous"),
            (15 * 60 + 30, date(2026, 12, 7), "cas-reference"),
            (15 * 60 + 40, date(2026, 12, 7), "matching"),
            (15 * 60 + 44, date(2026, 12, 7), "matching"),
            (15 * 60 + 45, date(2026, 12, 7), "transition"),
            (15 * 60 + 50, date(2026, 12, 7), "post-close"),
        )
        source = _repo_file("crates/backtest/src/session.rs").read_text(encoding="utf-8")
        for minutes, on, phase in vectors:
            assert nse_cash_phase(minutes, on=on) == phase
            minute = minutes % 60
            tick_phase = "cas" if phase == "cas-reference" else phase
            rust_call = f'nse_cash_phase_on(15 * 60 + {minute}, {on.year}, {on.month}, {on.day}), "{tick_phase}"'
            assert rust_call in source

    def test_undated_rust_phase_is_frozen_and_has_no_production_import(self) -> None:
        """The short Rust helper is the 3 Aug 2026 clock, and nothing else calls it."""
        session = _repo_file("crates/backtest/src/session.rs").read_text(encoding="utf-8")
        assert "FROZEN" in session
        assert "3 Aug 2026" in session
        bare = re.compile(r"\bnse_cash_phase\b(?!_on)")
        root = _repo_root()
        offenders: list[str] = []
        for path in root.rglob("*.rs"):
            if any(part in {"target", ".git"} for part in path.parts):
                continue
            # flinttrade-core's nse_cash_phase under crates/ takes the date; it is
            # not the ticks helper, and the core does not depend on the ticks crate.
            if path.relative_to(root).parts[0] == "crates":
                continue
            if path.name == "session.rs":
                continue
            # flinttrade-core's own dated clock shares the name; it is not the tick helper.
            if path.relative_to(root).parts[:2] == ("crates", "core"):
                continue
            text = path.read_text(encoding="utf-8", errors="ignore")
            if bare.search(text):
                offenders.append(str(path.relative_to(root)))
        assert offenders == []

    def test_nfo_close_moves_on_dec_7_and_bfo_does_not(self) -> None:
        assert get_market_hours("NFO", date(2026, 12, 6)) == (time(9, 15), time(15, 40))
        assert get_market_hours("NFO", date(2026, 12, 7)) == (time(9, 15), time(15, 45))
        assert get_market_hours("BFO", date(2026, 12, 6)) == (time(9, 15), time(15, 40))
        assert get_market_hours("BFO", date(2026, 12, 7)) == (time(9, 15), time(15, 45))

    @pytest.mark.parametrize("segment", ["NFO", "BFO"])
    @pytest.mark.parametrize(
        ("session", "close"),
        [
            (date(2026, 8, 2), time(15, 30)),
            (date(2026, 8, 3), time(15, 40)),
            (date(2026, 12, 6), time(15, 40)),
            (date(2026, 12, 7), time(15, 45)),
        ],
    )
    def test_fno_close_follows_the_session_date(self, segment: str, session: date, close: time) -> None:
        assert get_market_hours(segment, session) == (time(9, 15), close)
        assert derivative_contract_close(segment, session) == close
        assert derivative_contract_close(segment, session, symbol="RELIANCE28JAN27FUT") == close

    def test_expiry_day_before_the_revision_keeps_the_segment_close(self) -> None:
        # Index contracts only stop early from 7 Dec 2026.
        assert derivative_contract_close("NFO", date(2026, 7, 28), symbol="NIFTY28JUL2624000CE") == time(15, 30)
        assert derivative_contract_close("NFO", date(2026, 8, 4), symbol="NIFTY04AUG2624000CE") == time(15, 40)

    def test_expiring_index_contract_closes_at_1530(self) -> None:
        calendar = [date(2026, 12, 10), date(2026, 12, 17)]
        assert derivative_contract_close(
            "NFO",
            date(2026, 12, 10),
            symbol="NIFTY10DEC2624000CE",
            expiry_calendar=calendar,
        ) == time(15, 30)
        assert derivative_contract_close(
            "NFO",
            date(2026, 12, 10),
            symbol="NIFTY17DEC2624000CE",
            expiry_calendar=calendar,
        ) == time(15, 45)

    def test_stock_derivatives_run_until_1545_including_expiry_day(self) -> None:
        calendar = [date(2026, 12, 10)]
        assert derivative_contract_close(
            "NFO",
            date(2026, 12, 10),
            symbol="RELIANCE10DEC26FUT",
            expiry_calendar=calendar,
        ) == time(15, 45)
        assert derivative_contract_close(
            "NFO",
            date(2026, 12, 8),
            symbol="RELIANCE10DEC26FUT",
            expiry_calendar=calendar,
        ) == time(15, 45)

    def test_unknown_index_expiry_fails_closed(self) -> None:
        session = date(2026, 12, 10)
        symbol = "NIFTY10DEC2624000CE"
        assert derivative_contract_close("NFO", session, symbol=symbol, expiry_calendar=None) == time(15, 30)
        assert derivative_contract_close(
            "NFO",
            session,
            symbol="NIFTY17DEC2624000CE",
            expiry_calendar=None,
        ) == time(15, 45)
        assert derivative_contract_close("NFO", session, symbol=symbol, expiry_calendar=[]) is None
        assert (
            derivative_contract_close(
                "NFO",
                session,
                symbol=symbol,
                expiry_calendar=[date(2026, 12, 17)],
            )
            is None
        )
        assert (
            derivative_contract_close(
                "NFO",
                session,
                symbol="NIFTY",
                expiry_calendar=[date(2026, 12, 10)],
            )
            is None
        )
        assert derivative_contract_close("NFO", session, symbol="NOT A CONTRACT") is None
        assert (
            derivative_contract_close(
                "NFO",
                date(2026, 12, 11),
                symbol="NIFTY10DEC2624000CE",
            )
            is None
        )
        assert derivative_contract_close(
            "NFO",
            date(2026, 12, 11),
            symbol="NIFTY10DEC2624000CE",
            risk_increasing=False,
        ) == time(15, 45)

    def test_every_listed_index_closes_at_1530_on_its_expiry_day(self) -> None:
        session = date(2026, 12, 10)
        earlier = date(2026, 12, 9)
        for name in flinttrade_native.index_codes():
            assert flinttrade_native.classify_symbol(name) == "index"
            symbol = f"{name}10DEC26FUT"
            assert derivative_contract_close("NFO", session, symbol=symbol) == time(15, 30), name
            assert derivative_contract_close("BFO", session, symbol=symbol) == time(15, 30), name
            assert derivative_contract_close("NFO", earlier, symbol=symbol) == time(15, 45), name

    def test_bfo_uses_the_same_expiry_close_as_nse(self) -> None:
        assert derivative_contract_close(
            "BFO",
            date(2026, 12, 10),
            symbol="SENSEX10DEC2680000CE",
            expiry_calendar=[date(2026, 12, 10)],
        ) == time(15, 30)
        assert derivative_contract_close(
            "BFO",
            date(2026, 12, 10),
            symbol="RELIANCE10DEC26FUT",
            expiry_calendar=[date(2026, 12, 10)],
        ) == time(15, 45)
        assert derivative_contract_close(
            "BFO",
            date(2026, 12, 4),
            symbol="SENSEX04DEC2680000CE",
            expiry_calendar=[date(2026, 12, 4)],
        ) == time(15, 40)

    def test_muhurat_still_overrides(self) -> None:
        open_t, close_t = get_market_hours("NFO", date(2026, 11, 8))
        assert open_t == time(14, 20)
        assert close_t == time(15, 40)
        assert derivative_contract_close(
            "NFO",
            date(2026, 11, 8),
            symbol="NIFTY08NOV2624000CE",
            expiry_calendar=[date(2026, 11, 8)],
        ) == time(15, 40)
        assert nse_cash_phase(15 * 60 + 20, on=date(2026, 11, 8)) == "cas"

    def test_index_expiry_before_the_revision_does_not_close_early(self) -> None:
        assert derivative_contract_close(
            "NFO",
            date(2026, 12, 4),
            symbol="NIFTY04DEC2624000CE",
            expiry_calendar=[date(2026, 12, 4)],
        ) == time(15, 40)


def _repo_root() -> Path:
    return Path(__file__).resolve().parents[4]


def _repo_file(relative: str) -> Path:
    return _repo_root() / relative
