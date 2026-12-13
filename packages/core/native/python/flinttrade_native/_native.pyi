CORE_VERSION: str

def codes() -> list[tuple[str, list[str]]]: ...
def exchange_is_quote_only(code: str) -> bool: ...
def opposite_side(code: str) -> str: ...

# Market sessions. Dates are ISO strings, times "HH:MM:SS", instants RFC 3339
# with their offset. A contract is (kind, expiry): kind is "segment",
# "unreadable", "equity", "index" or "other".
Contract = tuple[str, str | None]
#: (date, kind, open, close, exchanges, pre_open)
Special = tuple[str, str, str, str, list[str], str | None]
#: A supplied session: (date, open, close, exchanges, pre_open)
SuppliedSpecial = tuple[str, str, str, list[str], str | None]
#: (exchange, phase, order_entry, order_close, square_off, reason)
Decision = tuple[str, str | None, str, str | None, str | None, str]
#: (date, closed exchanges or "*", sessions as (exchange, start, end, symbols))
CalendarDay = tuple[str, list[str], list[tuple[str, str, str, list[str]]]]

def session_standard_hours(exchange: str, on: str) -> tuple[str, str]: ...
def session_market_hours(exchange: str, on: str) -> tuple[str, str]: ...
def session_special(on: str, exchange: str | None = None) -> Special | None: ...
def session_upcoming(from_: str, limit: int) -> list[Special]: ...
def session_nse_cash_phase(minutes: int, on: str) -> str: ...
def session_muhurat_equity_phase(minutes: int) -> str: ...
def session_cash_auction_order_entry(at: str) -> bool | None: ...
def session_contract_close(
    exchange: str,
    on: str,
    contract: Contract,
    expiry_calendar: list[str] | None = None,
    risk_increasing: bool = True,
    apply_special: bool = True,
) -> str | None: ...
def session_authoritative_expiry(
    contract: Contract, expiry_calendar: list[str] | None = None, risk_increasing: bool = True
) -> str | None: ...
def session_decision(
    exchange: str,
    at: str,
    symbol: str | None = None,
    contract: Contract | None = None,
    expiry_calendar: list[str] | None = None,
    risk_increasing: bool = True,
    apply_special: bool = True,
) -> Decision: ...
def session_fo_state(at: str, sessions: list[SuppliedSpecial] | None, exchange: str = "NFO") -> str: ...
def session_muhurat_amo_note(
    at: str, sessions: list[SuppliedSpecial] | None, exchange: str = "NFO"
) -> tuple[str, int, int, int, int, int] | None: ...
def session_muhurat_funds_note(at: str, sessions: list[SuppliedSpecial] | None, exchange: str = "NFO") -> bool: ...
def session_deploy_frozen(exchanges: list[str] | None, at: str) -> bool: ...

class SessionCalendar:
    def __init__(self, days: list[CalendarDay] = ..., holidays: list[str] = ...) -> None: ...
    def market_session(
        self,
        exchange: str,
        on: str,
        symbol: str | None = None,
        contract: Contract | None = None,
        expiry_calendar: list[str] | None = None,
        risk_increasing: bool = True,
    ) -> tuple[str, str] | None: ...
    def admit(
        self,
        exchange: str,
        at: str,
        symbol: str | None = None,
        contract: Contract | None = None,
        expiry_calendar: list[str] | None = None,
        risk_increasing: bool = True,
    ) -> Decision: ...
    def is_market_open(
        self,
        exchange: str,
        at: str,
        symbol: str | None = None,
        contract: Contract | None = None,
        expiry_calendar: list[str] | None = None,
        risk_increasing: bool = True,
    ) -> bool: ...
    def session_active(
        self,
        exchange: str,
        at: str,
        symbol: str | None = None,
        contract: Contract | None = None,
        expiry_calendar: list[str] | None = None,
        risk_increasing: bool = True,
    ) -> bool: ...
    def time_to_square_off(
        self, exchange: str, at: str, symbol: str | None = None, contract: Contract | None = None
    ) -> int | None: ...
    def should_square_off(
        self,
        exchange: str,
        at: str,
        symbol: str | None = None,
        contract: Contract | None = None,
        expiry_calendar: list[str] | None = None,
    ) -> bool: ...
    def next_open(
        self, exchange: str, at: str, symbol: str | None = None, contract: Contract | None = None
    ) -> str | None: ...
    def next_close(
        self, exchange: str, at: str, symbol: str | None = None, contract: Contract | None = None
    ) -> str | None: ...
