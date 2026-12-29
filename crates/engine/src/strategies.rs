//! The user's saved strategies: `/api/v1/strategy-files`.
//!
//! - `GET` lists them and `POST` saves a new one, with what it was imported
//!   from: `{"strategy": …, "origin": {"platform", "source", "report"}}`;
//! - `/removed` lists the ones taken off the list;
//! - `/{id}`: `GET` opens the latest version, `PUT {"after", "strategy"}`
//!   saves a change made on version `after`, `DELETE` takes it off the list;
//! - `/{id}/versions` and `/{id}/versions/{number}`: every version saved;
//! - `/{id}/origin`: the import's original text and report;
//! - `POST /{id}/restore` brings a removed one back.
//!
//! Every route asks for a signed-in session and none of them holds the
//! engine's state. Saving never starts a strategy, and nothing here reaches
//! an order. The files are kept by [`flinttrade_store::strategies`].

use flinttrade_store::strategies::{Origin, StrategiesDb, StrategiesError};
use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::file::Problem;
use http::{Method, StatusCode};
use serde_json::{Map, Value, json};

use crate::order_limits::signed_in;
use crate::{Request, Response, Services, not_allowed, not_found};

/// Where the routes are.
pub const FILES_PATH: &str = "/api/v1/strategy-files";

/// The largest body these routes take: a strategy and an original of 4 MB
/// each, and the report on it.
pub const MOST_BODY_BYTES: usize = 24 << 20;

/// One of the routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// The list.
    Files,
    /// The ones that were removed.
    Removed,
    /// One strategy.
    File(i64),
    /// Its versions.
    Versions(i64),
    /// One of them.
    Version(i64, i64),
    /// What it was imported from.
    Origin(i64),
    /// Bringing it back.
    Restore(i64),
}

impl Route {
    /// Whether it answers `method`.
    #[must_use]
    pub fn takes(self, method: &Method) -> bool {
        match self {
            Self::Files => matches!(*method, Method::GET | Method::POST),
            Self::File(_) => matches!(*method, Method::GET | Method::PUT | Method::DELETE),
            Self::Restore(_) => *method == Method::POST,
            Self::Removed | Self::Versions(_) | Self::Version(..) | Self::Origin(_) => {
                *method == Method::GET
            }
        }
    }
}

/// Whether `path` is under these routes, whether or not one of them has it.
#[must_use]
pub fn is_ours(path: &str) -> bool {
    path.strip_prefix(FILES_PATH)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The route at `path`.
#[must_use]
pub fn route_of(path: &str) -> Option<Route> {
    let rest = path.strip_prefix(FILES_PATH)?;
    if rest.is_empty() {
        return Some(Route::Files);
    }
    let rest = rest.strip_prefix('/')?;
    if rest == "removed" {
        return Some(Route::Removed);
    }
    let parts: Vec<&str> = rest.split('/').collect();
    let id = number(parts[0])?;
    match parts[1..] {
        [] => Some(Route::File(id)),
        ["versions"] => Some(Route::Versions(id)),
        ["versions", version] => Some(Route::Version(id, number(version)?)),
        ["origin"] => Some(Route::Origin(id)),
        ["restore"] => Some(Route::Restore(id)),
        _ => None,
    }
}

/// A number as these paths write it: digits alone, and never 0.
fn number(text: &str) -> Option<i64> {
    let digits = text.bytes().all(|byte| byte.is_ascii_digit());
    text.parse().ok().filter(|&number| digits && number > 0)
}

type Answer = Result<Response, Response>;

/// Answers one request under [`FILES_PATH`].
pub fn handle(services: &Services, request: &Request) -> Response {
    let Some(route) = route_of(&request.path) else {
        return not_found();
    };
    if !route.takes(&request.method) {
        return not_allowed();
    }
    if !signed_in(services, request) {
        return Response::error(StatusCode::UNAUTHORIZED, "Unauthorized");
    }
    answer(services, request, route).unwrap_or_else(|refused| refused)
}

fn answer(services: &Services, request: &Request, route: Route) -> Answer {
    let path = services.strategies.as_ref().ok_or_else(unavailable)?;
    let mut db = StrategiesDb::open(path).map_err(refused)?;
    let now_ms = services.clock.now().unix_millis();
    match (route, &request.method) {
        (Route::Files, &Method::POST) => {
            let body = request.json_object();
            let strategy = strategy(&body)?;
            let origin = origin(&body)?;
            let id = db
                .create(&strategy, origin.as_ref(), now_ms)
                .map_err(refused)?;
            Ok(Response {
                status: StatusCode::CREATED,
                ..done(json!({"id": id, "version": 1}))
            })
        }
        (Route::Files, _) => {
            let strategies = db.list().map_err(refused)?;
            Ok(done(json!({ "strategies": strategies })))
        }
        (Route::Removed, _) => {
            let strategies = db.removed().map_err(refused)?;
            Ok(done(json!({ "strategies": strategies })))
        }
        (Route::File(id), &Method::PUT) => {
            let body = request.json_object();
            let after = body.get("after").and_then(Value::as_i64).ok_or_else(|| {
                Response::coded(
                    StatusCode::BAD_REQUEST,
                    "bad_version",
                    "Not saved. The request does not say which version was changed.",
                )
            })?;
            let version = db
                .save(id, after, &strategy(&body)?, now_ms)
                .map_err(refused)?;
            Ok(done(json!({"id": id, "version": version})))
        }
        (Route::File(id), &Method::DELETE) => {
            db.remove(id, now_ms).map_err(refused)?;
            Ok(done(json!({ "id": id })))
        }
        (Route::File(id), _) => {
            // The newest version by its number, so the two always agree even
            // when another window saves in between.
            let versions = db.versions(id).map_err(refused)?;
            let latest = versions.first().ok_or_else(missing)?.number;
            opened(&db, id, latest)
        }
        (Route::Version(id, version), _) => opened(&db, id, version),
        (Route::Versions(id), _) => {
            let versions = db.versions(id).map_err(refused)?;
            Ok(done(json!({"id": id, "versions": versions})))
        }
        (Route::Origin(id), _) => {
            let origin = db.origin(id).map_err(refused)?;
            Ok(done(json!({"id": id, "origin": origin})))
        }
        (Route::Restore(id), _) => {
            db.restore(id).map_err(refused)?;
            Ok(done(json!({ "id": id })))
        }
    }
}

fn opened(db: &StrategiesDb, id: i64, version: i64) -> Answer {
    let strategy = db.load(id, Some(version)).map_err(refused)?;
    Ok(done(
        json!({"id": id, "version": version, "strategy": strategy}),
    ))
}

fn done(data: Value) -> Response {
    Response::new(StatusCode::OK, json!({"status": "success", "data": data}))
}

/// The strategy in a body, checked as a saved file is when it is opened.
fn strategy(body: &Map<String, Value>) -> Result<StrategyFile, Response> {
    let text = body
        .get("strategy")
        .map(ToString::to_string)
        .unwrap_or_default();
    StrategyFile::from_json(&text).map_err(|problems| mistakes(&problems))
}

fn origin(body: &Map<String, Value>) -> Result<Option<Origin>, Response> {
    let Some(origin) = body.get("origin").filter(|origin| !origin.is_null()) else {
        return Ok(None);
    };
    let text = |name| {
        origin
            .get(name)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(ToOwned::to_owned)
    };
    let read = || {
        Some(Origin {
            platform: text("platform")?,
            source: text("source")?,
            report: origin
                .get("report")
                .filter(|report| report.is_object())?
                .clone(),
        })
    };
    read().map(Some).ok_or_else(|| {
        Response::coded(
            StatusCode::BAD_REQUEST,
            "bad_origin",
            "Not saved. An import needs its platform, its original text and its report.",
        )
    })
}

fn mistakes(problems: &[Problem]) -> Response {
    let listed: Vec<Value> = problems
        .iter()
        .map(|problem| json!({"place": problem.place, "message": problem.message}))
        .collect();
    let mut refused = Response::coded(
        StatusCode::BAD_REQUEST,
        "strategy_mistakes",
        "Not saved. The strategy has mistakes.",
    );
    refused.body["problems"] = Value::Array(listed);
    refused
}

fn missing() -> Response {
    Response::coded(
        StatusCode::NOT_FOUND,
        "strategy_not_found",
        "There is no such strategy or version.",
    )
}

fn unavailable() -> Response {
    Response::coded(
        StatusCode::SERVICE_UNAVAILABLE,
        "strategies_unavailable",
        "Your strategies could not be read or saved. Try again in a moment.",
    )
}

fn refused(error: StrategiesError) -> Response {
    match error {
        StrategiesError::NotFound => missing(),
        StrategiesError::Changed { latest } => {
            let mut refused = Response::coded(
                StatusCode::CONFLICT,
                "strategy_changed",
                "Not saved. A newer version was saved in the meantime. Open it first.",
            );
            refused.body["latest"] = json!(latest);
            refused
        }
        StrategiesError::Problems(problems) => mistakes(&problems),
        StrategiesError::TooLarge => Response::coded(
            StatusCode::PAYLOAD_TOO_LARGE,
            "origin_too_large",
            "Not saved. The original is larger than 4 MB.",
        ),
        StrategiesError::Newer(_) => Response::coded(
            StatusCode::SERVICE_UNAVAILABLE,
            "strategies_newer",
            "Your strategies were saved by a newer FlintTrade. Update FlintTrade to open them.",
        ),
        StrategiesError::Sqlite(_) | StrategiesError::Io(_) | StrategiesError::Report(_) => {
            unavailable()
        }
    }
}
