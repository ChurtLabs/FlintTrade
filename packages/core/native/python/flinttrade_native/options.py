"""Option maths from ``flinttrade_core::options``, for the Python callers.

Black-76 on the forward is the model. Greeks are per unit and unrounded:
vega per volatility point, theta per calendar day, rho per rate point; at or
after the expiry cut-off an option is settled (delta 1 or 0, the rest 0).
Every function that discounts takes the risk-free rate (the 91-day Treasury
bill yield) with ``rate_from``, the ISO date it applies from; there is no
default rate. Implied volatility answers ``(None, reason_code)`` when there
is none. Gamma exposure and max pain answer ``None`` when the open-interest
unit is ``UNKNOWN``. Refusals raise ``ValueError`` whose argument is a
stable code.
"""

from flinttrade_native._native import (
    options_black76_greeks,
    options_black76_price,
    options_black_scholes_greeks,
    options_black_scholes_price,
    options_broker_oi_unit,
    options_forward,
    options_gamma_exposure,
    options_implied_volatility,
    options_max_pain,
    options_normal_cdf,
    options_open_interest,
    options_payoff_at_expiry,
    options_payoff_summary,
    options_position_greeks,
    options_position_value,
    options_probability_of_profit,
    options_years_from_days,
    options_years_to_expiry,
)

__all__ = [
    "options_black76_greeks",
    "options_black76_price",
    "options_black_scholes_greeks",
    "options_black_scholes_price",
    "options_broker_oi_unit",
    "options_forward",
    "options_gamma_exposure",
    "options_implied_volatility",
    "options_max_pain",
    "options_normal_cdf",
    "options_open_interest",
    "options_payoff_at_expiry",
    "options_payoff_summary",
    "options_position_greeks",
    "options_position_value",
    "options_probability_of_profit",
    "options_years_from_days",
    "options_years_to_expiry",
]
