//! The problem and crash report routes, for the desk on this computer only.
//!
//! `flinttrade_report` decides what a report may hold. This shows the reports
//! that wait and sends one to [`RECEIVER`] when the user says so. The user can
//! open a report as a GitHub issue instead.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use flinttrade_report::{Broker, Choice, Facts, Mode, Report, ReportError, Reports, Screen};
use flinttrade_store::Workspace;
use flinttrade_store::backup::desk_folder;
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Map, Value, json};

use crate::engine;
use crate::local::{SignedIn, refuse};
use crate::proxy::Body;

/// Where reports are sent: the project's receiving page, whose code is in
/// `reports/` of the website's repository. It refuses a line it does not know,
/// so a change to `Report::text` goes there first.
pub const RECEIVER: Option<&str> = Some("https://flinttrade-reports.churtlabs.workers.dev/");

const SEND_WITHIN: Duration = Duration::from_secs(20);
/// How often to look for a crash report to send, when the user chose that.
const LOOK_EVERY: Duration = Duration::from_hours(1);

/// Where the desk and the engine keep their reports: beside the desk's own
/// logs, which no backup or snapshot takes. `None` when the system does not
/// say where settings go.
#[must_use]
pub fn folder() -> Option<PathBuf> {
    desk_folder().map(|folder| folder.join("logs").join("problem-reports"))
}

/// Sends reports to one address.
#[derive(Debug, Clone)]
pub struct Sender {
    reports: Reports,
    receiver: Option<String>,
}

impl Sender {
    /// Sends `reports` to `receiver`; without one, sending is refused.
    #[must_use]
    pub fn new(reports: Reports, receiver: Option<&str>) -> Self {
        Self {
            reports,
            receiver: receiver.map(str::to_owned),
        }
    }

    /// Sends the text the user was shown, and nothing else.
    async fn send(&self, number: &str) -> Result<(), (StatusCode, String)> {
        let Some(receiver) = &self.receiver else {
            return Err((
                StatusCode::CONFLICT,
                "Reports can't be sent from the app yet. You can open this one as a GitHub issue."
                    .to_owned(),
            ));
        };
        let kept = self.reports.find(number).map_err(told)?;
        if kept.sent {
            return Ok(());
        }
        let sent = async {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(SEND_WITHIN)
                .build()?
                .post(receiver)
                .header("Content-Type", "text/plain; charset=utf-8")
                .body(kept.report.text())
                .send()
                .await
        }
        .await;
        if !sent.is_ok_and(|answer| answer.status().is_success()) {
            return Err((
                StatusCode::BAD_GATEWAY,
                "The report was not sent. It is still here, so you can try again.".to_owned(),
            ));
        }
        self.reports.mark_sent(number).map_err(told)
    }

    /// Sends the crash reports that wait, for a user who chose that.
    pub async fn send_waiting(&self) {
        if self.receiver.is_none() {
            return;
        }
        for report in self.reports.waiting() {
            if self.reports.settings().choice != Choice::Send {
                return;
            }
            // One the user wrote, or put a note on, waits for the user.
            if report.is_plain_crash() && self.send(&report.number).await.is_err() {
                return;
            }
        }
    }

    /// Does that now and every hour.
    pub async fn keep_sending(self) {
        loop {
            self.send_waiting().await;
            tokio::time::sleep(LOOK_EVERY).await;
        }
    }
}

/// The report routes.
pub struct ReportRoutes {
    sender: Sender,
    signed_in: SignedIn,
}

impl std::fmt::Debug for ReportRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReportRoutes").finish_non_exhaustive()
    }
}

impl ReportRoutes {
    /// The reports of `sender`, for the users of `workspace`.
    #[must_use]
    pub fn new(workspace: &Workspace, sender: Sender) -> Self {
        Self {
            sender,
            signed_in: SignedIn::new(workspace.root()),
        }
    }

    /// Whether `path` is one of these.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        path == "/v1/reports" || path.starts_with("/v1/reports/")
    }

    /// Answers a report route.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        match self.signed_in.read(request, peer).await {
            Ok(request) => engine::answer(self.act(&request).await),
            Err(refused) => *refused,
        }
    }

    async fn act(&self, request: &flinttrade_engine::Request) -> flinttrade_engine::Response {
        let reports = &self.sender.reports;
        let body = request.json_object();
        let number = text(&body, "number").unwrap_or_default();
        if request.method == Method::GET {
            return if request.path == "/v1/reports" {
                self.standing(None)
            } else {
                refuse(StatusCode::NOT_FOUND, "Not found")
            };
        }
        let done = match request.path.as_str() {
            "/v1/reports/settings" => match choice(&body) {
                Some(choice) => reports.choose(choice).map(|()| None).map_err(told),
                None => {
                    return refuse(StatusCode::BAD_REQUEST, "Choose ask, send or never.");
                }
            },
            "/v1/reports/write" => match facts(&body) {
                Some(facts) => reports
                    .write(facts, text(&body, "note").unwrap_or_default())
                    .map(Some)
                    .map_err(told),
                None => {
                    return refuse(StatusCode::BAD_REQUEST, "This report cannot be read.");
                }
            },
            "/v1/reports/note" => reports
                .add_note(number, text(&body, "note").unwrap_or_default())
                .map(Some)
                .map_err(told),
            "/v1/reports/send" => self.sender.send(number).await.map(|()| None),
            "/v1/reports/delete" => reports.delete(number).map(|()| None).map_err(told),
            _ => return refuse(StatusCode::NOT_FOUND, "Not found"),
        };
        match done {
            Ok(report) => self.standing(report.as_ref()),
            Err((status, message)) => refuse(status, &message),
        }
    }

    /// Everything the report screen shows, and the report just written.
    fn standing(&self, written: Option<&Report>) -> flinttrade_engine::Response {
        let reports = &self.sender.reports;
        let shown = |report: &Report| {
            json!({
                "number": report.number,
                // Exactly what is sent.
                "text": report.text(),
                "github_issue": report.github_issue(),
            })
        };
        let settings = reports.settings();
        let body = json!({
            "status": "success",
            "data": {
                "choice": settings.choice,
                "chosen": settings.chosen,
                "can_send": self.sender.receiver.is_some(),
                "written": written.map(shown),
                "waiting": reports.waiting().iter().map(shown).collect::<Vec<_>>(),
                "sent": reports.sent().iter().map(shown).collect::<Vec<_>>(),
            },
        });
        flinttrade_engine::Response::new(StatusCode::OK, body)
    }
}

fn text<'a>(body: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    body.get(name)?.as_str()
}

fn choice(body: &Map<String, Value>) -> Option<Choice> {
    serde_json::from_value(body.get("choice")?.clone()).ok()
}

/// The facts of a problem. `None` when a name is not on its list; a code of
/// the wrong shape is left out by the report itself.
fn facts(body: &Map<String, Value>) -> Option<Facts> {
    fn named<T>(
        body: &Map<String, Value>,
        name: &str,
        from: fn(&str) -> Option<T>,
    ) -> Option<Option<T>> {
        match body.get(name) {
            None | Some(Value::Null) => Some(None),
            Some(value) => from(value.as_str()?).map(Some),
        }
    }
    Some(Facts {
        screen: named(body, "screen", Screen::from_key)?,
        broker: named(body, "broker", Broker::from_key)?,
        mode: named(body, "mode", Mode::from_key)?,
        code: text(body, "code").map(str::to_owned),
        broker_code: text(body, "broker_code").map(str::to_owned),
        ..Facts::default()
    })
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "it is handed to map_err, which gives the error away"
)]
fn told(error: ReportError) -> (StatusCode, String) {
    let status = match error {
        ReportError::Off | ReportError::Full => StatusCode::CONFLICT,
        ReportError::NotFound => StatusCode::NOT_FOUND,
        ReportError::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, error.to_string())
}
