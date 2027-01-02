//! Approving the sale of shares held: the routes over
//! [`SellApproval`](flinttrade_brokers::approval::SellApproval).
//!
//! The person asks for each step themselves, in a full session that may
//! change accounts. Nothing here sells anything. The TPIN goes from the
//! depository to the person and from them to the depository's page.
//!
//! A broker may give the depository's page as HTML ([`ApprovalPage::Html`]).
//! That is someone else's page on FlintTrade's address, so it is served under
//! a content security policy that gives it an origin of its own: its scripts
//! reach nothing of FlintTrade's. Its address holds a random key and is good
//! for [`LASTS`].

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use flinttrade_brokers::approval::{ApprovalPage, ToApprove};
use flinttrade_brokers::{BrokerAccount, BrokerSession, ReadError};
use http::{HeaderValue, Response, StatusCode};
use serde_json::{Value, json};

use super::accounts::new_operation_id;
use super::{BrokerRoutes, READ_SCOPE, Refusal, WRITE_SCOPE, answer, refuse, refused, told};
use crate::link::AccountRef;
use crate::reply::{self, Body};

/// The address of a kept form, before its key.
pub(super) const FORMS: &str = "/api/v1/native/accounts/approval/";
/// How long a kept form can be opened.
const LASTS: Duration = Duration::from_secs(300);
/// The most forms kept at once.
const MOST: usize = 16;
/// The most shares in one approval.
const MOST_SHARES: usize = 100;

/// The forms waiting to be opened.
#[derive(Default)]
pub(super) struct Forms(Mutex<HashMap<String, (Instant, Bytes)>>);

impl Forms {
    /// Keeps `form` and gives its address.
    fn keep(&self, form: String) -> Option<String> {
        let key = new_operation_id().ok()?;
        let mut forms = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        forms.retain(|_, (kept, _)| kept.elapsed() < LASTS);
        if forms.len() >= MOST {
            return None;
        }
        forms.insert(key.clone(), (Instant::now(), Bytes::from(form)));
        Some(format!("{FORMS}{key}"))
    }

    /// The form kept under `key`.
    pub(super) fn show(&self, key: &str) -> Response<Body> {
        let forms = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let form = forms.get(key).filter(|(kept, _)| kept.elapsed() < LASTS);
        let Some((_, form)) = form else {
            return refuse(StatusCode::NOT_FOUND, "approval_page_expired");
        };
        let mut response = Response::new(reply::full(form.clone()));
        let headers = response.headers_mut();
        for (name, value) in [
            ("content-type", "text/html; charset=utf-8"),
            ("cache-control", "no-store"),
            ("referrer-policy", "no-referrer"),
            ("x-content-type-options", "nosniff"),
            (
                "content-security-policy",
                "sandbox allow-forms allow-scripts allow-popups allow-top-navigation; \
                 frame-ancestors 'none'",
            ),
        ] {
            headers.insert(name, HeaderValue::from_static(value));
        }
        response
    }
}

/// The shares a person named, each once and in whole units.
fn asked(body: &Value) -> Option<Vec<ToApprove>> {
    let rows = body.get("shares")?.as_array()?;
    let mut seen = BTreeSet::new();
    let shares: Option<Vec<ToApprove>> = rows
        .iter()
        .map(|row| {
            let isin = row.get("isin")?.as_str()?;
            let whole = isin.len() == 12
                && isin
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
            let units = u32::try_from(row.get("quantity")?.as_u64()?).ok()?;
            (whole && units > 0 && seen.insert(isin)).then(|| ToApprove {
                isin: isin.to_owned(),
                units,
            })
        })
        .collect();
    shares.filter(|shares| !shares.is_empty() && shares.len() <= MOST_SHARES)
}

impl BrokerRoutes {
    /// The broker and session to ask.
    async fn at(
        &self,
        account: &AccountRef,
    ) -> Result<(&Arc<dyn BrokerAccount>, Arc<BrokerSession>), Refusal> {
        self.accounts.wake().await;
        self.accounts
            .broker(&account.adapter)
            .zip(self.accounts.session(account))
            .ok_or_else(|| unavailable(ReadError::SignInNeeded))
    }

    /// `why` as a refusal. A session the broker no longer takes is forgotten.
    fn failed(
        &self,
        account: &AccountRef,
        session: &Arc<BrokerSession>,
        why: ReadError,
    ) -> Refusal {
        if why == ReadError::SignInNeeded {
            self.accounts.ended(account, session);
        }
        unavailable(why)
    }

    /// Which shares of the account may be sold.
    pub(super) async fn approvals(
        &self,
        request: &flinttrade_engine::Request,
        account: &AccountRef,
    ) -> Result<Response<Body>, Refusal> {
        self.allowed(request, READ_SCOPE)?;
        let (broker, session) = self.at(account).await?;
        let today = self.clock.now().date();
        let read = broker.approvals(&session, today).await;
        // Signed out here while the broker was being asked: say nothing.
        self.allowed(request, READ_SCOPE)?;
        let read = read.map_err(|why| self.failed(account, &session, why))?;
        Ok(success(&told(&read)))
    }

    /// Has the depository send the person their TPIN.
    pub(super) async fn approval_pin(
        &self,
        request: &flinttrade_engine::Request,
        account: &AccountRef,
    ) -> Result<Response<Body>, Refusal> {
        self.allowed(request, WRITE_SCOPE)?;
        let (broker, session) = self.at(account).await?;
        let sent = broker.send_pin(&session).await;
        sent.map_err(|why| self.failed(account, &session, why))?;
        Ok(success(&json!({"sent": true})))
    }

    /// The page to approve selling the shares in `body` on.
    pub(super) async fn approval_page(
        &self,
        request: &flinttrade_engine::Request,
        account: &AccountRef,
        body: &Value,
    ) -> Result<Response<Body>, Refusal> {
        self.allowed(request, WRITE_SCOPE)?;
        let shares = asked(body).ok_or_else(|| Box::new(refused(super::Refused::Invalid)))?;
        let (broker, session) = self.at(account).await?;
        let page = broker.approval_page(&session, &shares).await;
        self.allowed(request, WRITE_SCOPE)?;
        let url = match page.map_err(|why| self.failed(account, &session, why))? {
            ApprovalPage::Url(url) => url,
            ApprovalPage::Html(form) => self.forms.keep(form).ok_or_else(|| {
                Box::new(refuse(
                    StatusCode::TOO_MANY_REQUESTS,
                    "approval_pages_waiting",
                ))
            })?,
        };
        Ok(success(&json!({"url": url})))
    }
}

fn success(data: &Value) -> Response<Body> {
    answer(StatusCode::OK, json!({"status": "success", "data": data}))
}

fn unavailable(why: ReadError) -> Refusal {
    Box::new(answer(
        StatusCode::CONFLICT,
        json!({"error": "account_approval_unavailable", "reason": why.code()}),
    ))
}
