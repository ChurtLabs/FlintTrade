//! Row 26: a GTT body is refused on every submit route.
//!
//! A body whose `variety` reads as GTT in any case or spelling (`GTT`,
//! `g.t.t`, `g t t`) is HTTP 422 `gtt_unsupported`, before the mode guard,
//! the decision model, the safety layers, the Practice book or any broker.
//! A `variety` that is not text is HTTP 400 here, where the engine let it
//! through as no variety: a value the routes cannot read sends nothing.

use http::StatusCode;
use serde_json::{Map, Value};

use crate::http::Response;

/// The refusal's code.
pub const GTT_CODE: &str = "gtt_unsupported";

/// The refusal, in words.
pub const GTT_UNSUPPORTED_MESSAGE: &str = "Not placed. GTT orders aren't supported right now.";

/// The letters and digits of `text`, lower-cased: `G.T.T` is `gtt`.
#[must_use]
pub fn variety_token(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// The refusal for a GTT `variety`, or for one that is not text.
#[must_use]
pub fn variety_refusal(variety: Option<&Value>) -> Option<Response> {
    match variety {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => (variety_token(text) == "gtt").then(|| {
            Response::coded(
                StatusCode::UNPROCESSABLE_ENTITY,
                GTT_CODE,
                GTT_UNSUPPORTED_MESSAGE,
            )
        }),
        Some(_) => Some(Response::error(
            StatusCode::BAD_REQUEST,
            "Not placed. The order's variety must be text.",
        )),
    }
}

/// [`variety_refusal`] on a body's own `variety`.
#[must_use]
pub fn body_refusal(body: &Map<String, Value>) -> Option<Response> {
    variety_refusal(body.get("variety"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_spelling_of_gtt_is_refused() {
        for spelling in ["gtt", "GTT", "g.t.t", "g t t", " Gtt ", "G-T-T"] {
            let refused = variety_refusal(Some(&json!(spelling))).expect("refused");
            assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(refused.code(), GTT_CODE);
            assert_eq!(refused.message(), GTT_UNSUPPORTED_MESSAGE);
        }
        for other in ["regular", "amo", "", "gt"] {
            assert!(variety_refusal(Some(&json!(other))).is_none(), "{other}");
        }
        assert!(variety_refusal(None).is_none());
        assert!(variety_refusal(Some(&Value::Null)).is_none());
        assert_eq!(
            variety_refusal(Some(&json!(["gtt"])))
                .expect("refused")
                .status,
            StatusCode::BAD_REQUEST
        );
    }
}
