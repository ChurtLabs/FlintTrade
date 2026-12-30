//! Signing in to Upstox and reading the account, over the official SDK's
//! client.
//!
//! The SDK's own answer types are strict: one exchange or product it has
//! not heard of fails the whole answer, which would waste a single-use
//! sign-in code or hide a position. So the answers are read here, field by
//! field.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use flinttrade_core::accounts::book::{Book, Funds, Holding, OrderRow, Position, Trade, Unread};
use flinttrade_core::brokers::Broker;
use serde_json::Value;
use time::{Date, OffsetDateTime, Time};
use upstox_client::apis::configuration::Configuration;

use super::{SdkTransport, mapping, reads};
use crate::account::{AccountReads, Call, ReadError};
use crate::approval::{self, Approvals, SellApproval};
use crate::error::WriteError;
use crate::kept::{self, Kept, KeptReads};
use crate::secret::AccessToken;
use crate::signin::{
    self, BrokerSession, BrokerSignIn, Field, Given, SignInError, Step, Way, required,
};
use crate::transport::{Method, Request, Response, Transport as _, encode_query};

const DIALOG_PATH: &str = "/v2/login/authorization/dialog";
const TOKEN_PATH: &str = "/v2/login/authorization/token";
const FUNDS_PATH: &str = "/v3/user/get-funds-and-margin";
const PROFILE_PATH: &str = "/v2/user/profile";
const HOLDINGS_PATH: &str = "/v2/portfolio/long-term-holdings";
pub(super) const PRICE_PATH: &str = "/v3/market-quote/ltp";
const TRADES_PATH: &str = "/v2/order/trades/get-trades-for-day";

/// How long one call may take.
const CALL_LIMIT: Duration = Duration::from_secs(20);
/// Upstox ends every trading token at 3:30 in the morning in India.
const DAY_ENDS: Time = time::macros::time!(03:30);
/// A token good for longer than any trading token is a read-only one.
const LONGEST_TRADING_TOKEN: time::Duration = time::Duration::hours(36);

const WAYS: &[Way] = &[
    Way {
        code: "browser",
        fields: &[
            Field {
                name: "api_key",
                hidden: false,
                once: false,
            },
            Field {
                name: "api_secret",
                hidden: true,
                once: false,
            },
        ],
    },
    Way {
        code: "token",
        fields: &[Field {
            name: "access_token",
            hidden: true,
            once: false,
        }],
    },
];

/// Upstox's own address, each call given up after `limit`. A redirect is not
/// followed, so no secret goes on to another address.
///
/// # Errors
///
/// When the HTTP client cannot be made.
pub fn live_configuration(limit: Duration) -> Result<Configuration, reqwest::Error> {
    let mut configuration = Configuration::new();
    configuration.client = reqwest::Client::builder()
        .timeout(limit)
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    Ok(configuration)
}

/// Upstox's sign-in and account reads.
///
/// Two ways in: `browser`, Upstox's own page with the person's API app, and
/// `token`, a token made on Upstox's site and pasted. A year-long analytics
/// token may only read.
#[derive(Debug, Clone)]
pub struct UpstoxAccount {
    pub(super) configuration: Configuration,
    transport: SdkTransport,
}

impl UpstoxAccount {
    /// Over `configuration`: its address and HTTP client. Its own tokens are
    /// never sent.
    #[must_use]
    pub fn new(configuration: Configuration) -> Self {
        Self {
            transport: SdkTransport::new(configuration.clone()),
            configuration,
        }
    }

    /// Over Upstox's own address ([`live_configuration`]).
    ///
    /// # Errors
    ///
    /// When the HTTP client cannot be made.
    pub fn live() -> Result<Self, reqwest::Error> {
        Ok(Self::new(live_configuration(CALL_LIMIT)?))
    }

    async fn read(&self, token: &AccessToken, path: &'static str) -> Result<Value, ReadError> {
        self.ask(token, path, Vec::new()).await
    }

    pub(super) async fn ask(
        &self,
        token: &AccessToken,
        path: &'static str,
        query: Vec<(&'static str, String)>,
    ) -> Result<Value, ReadError> {
        self.answered(
            token,
            &Request {
                method: Method::Get,
                path,
                query,
                body: None,
            },
        )
        .await
    }

    /// The answer to `request`, which must change nothing at Upstox.
    pub(super) async fn answered(
        &self,
        token: &AccessToken,
        request: &Request,
    ) -> Result<Value, ReadError> {
        if token.is_empty() {
            return Err(ReadError::SignInNeeded);
        }
        let response = self
            .transport
            .send(token, request)
            .await
            .map_err(|_| ReadError::NoAnswer)?;
        read_answer(&response)
    }

    /// Exchanges a single-use code for the day's token.
    async fn exchange(
        &self,
        given: &Given,
        redirect: &str,
        code: &str,
        now: OffsetDateTime,
    ) -> Result<BrokerSession, SignInError> {
        let form = encode_query(&[
            ("code", code.to_owned()),
            ("client_id", required(given, "api_key")?.to_owned()),
            ("client_secret", required(given, "api_secret")?.to_owned()),
            ("redirect_uri", redirect.to_owned()),
            ("grant_type", "authorization_code".to_owned()),
        ]);
        let response = self
            .transport
            .send_form(TOKEN_PATH, form)
            .await
            .map_err(|_| SignInError::Unknown)?;
        if !(200..300).contains(&response.status) {
            return Err(refusal(&response));
        }
        // From here on the code is spent, so a bad answer is an unknown one.
        let answer: Value =
            serde_json::from_str(&response.body).map_err(|_| SignInError::Unknown)?;
        let text = |name: &str| {
            answer
                .get(name)
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .map(ToOwned::to_owned)
                .ok_or(SignInError::Unknown)
        };
        Ok(BrokerSession {
            user_id: text("user_id")?,
            token: AccessToken::new(text("access_token")?),
            read_only: false,
            expires_at: signin::next(DAY_ENDS, now),
        })
    }

    /// Checks a pasted token with one price, which every kind of token may
    /// read. An analytics token reads the account only from an address
    /// registered with Upstox, so asking for the holdings would refuse a
    /// token that is good for live prices.
    async fn paste(
        &self,
        given: &Given,
        now: OffsetDateTime,
    ) -> Result<BrokerSession, SignInError> {
        let token = required(given, "access_token")?;
        let (user_id, expires_at) = claims(token).ok_or(SignInError::BadToken)?;
        if expires_at <= now {
            return Err(SignInError::Expired);
        }
        let token = AccessToken::new(token.to_owned());
        let request = Request {
            method: Method::Get,
            path: PRICE_PATH,
            query: vec![("instrument_key", "NSE_INDEX|Nifty 50".to_owned())],
            body: None,
        };
        let response = self
            .transport
            .send(&token, &request)
            .await
            .map_err(|_| SignInError::Unknown)?;
        if !(200..300).contains(&response.status) {
            return Err(refusal(&response));
        }
        Ok(BrokerSession {
            user_id,
            token,
            read_only: expires_at - now > LONGEST_TRADING_TOKEN,
            expires_at,
        })
    }
}

/// Whose token it is and when it ends, from the token itself. Nothing is
/// trusted for it: Upstox is asked next.
fn claims(token: &str) -> Option<(String, OffsetDateTime)> {
    let mut parts = token.split('.');
    let (_, body, _) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let body = URL_SAFE_NO_PAD.decode(body.trim_end_matches('=')).ok()?;
    let claims: Value = serde_json::from_slice(&body).ok()?;
    let user = claims.get("sub")?.as_str().filter(|sub| !sub.is_empty())?;
    let ends = OffsetDateTime::from_unix_timestamp(claims.get("exp")?.as_i64()?).ok()?;
    Some((user.to_owned(), ends))
}

/// A 4xx is Upstox saying no, but for its own timeout; anything else leaves
/// the outcome unknown.
fn refusal(response: &Response) -> SignInError {
    match mapping::broker_error(response) {
        error @ WriteError::Broker { .. } if !error.refused() => SignInError::Unknown,
        WriteError::Broker { broker_code, .. } => SignInError::Refused { broker_code },
        _ => SignInError::Unknown,
    }
}

fn read_answer(response: &Response) -> Result<Value, ReadError> {
    match response.status {
        401 => return Err(ReadError::SignInNeeded),
        423 => return Err(ReadError::Maintenance),
        429 => return Err(ReadError::TooFast),
        _ => {}
    }
    mapping::answer(response, WriteError::ReadInvalid).map_err(|error| match error {
        WriteError::Broker { kind, .. } => ReadError::Broker(kind),
        _ => ReadError::Unreadable,
    })
}

impl BrokerSignIn for UpstoxAccount {
    fn broker(&self) -> Broker {
        Broker::Upstox
    }

    fn ways(&self) -> &'static [Way] {
        WAYS
    }

    fn begin<'a>(
        &'a self,
        way: &'a str,
        given: &'a Given,
        redirect: &'a str,
        state: &'a str,
        now: OffsetDateTime,
    ) -> Call<'a, Step, SignInError> {
        Box::pin(async move {
            match way {
                "browser" => {
                    // Asked for now, not after the person has signed in.
                    required(given, "api_secret")?;
                    let query = encode_query(&[
                        ("response_type", "code".to_owned()),
                        ("client_id", required(given, "api_key")?.to_owned()),
                        ("redirect_uri", redirect.to_owned()),
                        ("state", state.to_owned()),
                    ]);
                    let base = &self.configuration.base_path;
                    Ok(Step::Open {
                        url: format!("{base}{DIALOG_PATH}?{query}"),
                    })
                }
                "token" => self.paste(given, now).await.map(Step::Done),
                _ => Err(SignInError::UnknownWay),
            }
        })
    }

    fn finish<'a>(
        &'a self,
        way: &'a str,
        given: &'a Given,
        redirect: &'a str,
        returned: &'a [(String, String)],
        now: OffsetDateTime,
    ) -> Call<'a, BrokerSession, SignInError> {
        Box::pin(async move {
            if way != "browser" {
                return Err(SignInError::UnknownWay);
            }
            let code = returned
                .iter()
                .find(|(name, code)| name == "code" && !code.trim().is_empty())
                .map(|(_, code)| code.as_str())
                .ok_or(SignInError::Cancelled)?;
            self.exchange(given, redirect, code, now).await
        })
    }
}

/// Approving a sale is for Upstox's own app; its API says whether a DDPI or
/// power of attorney makes it needless.
impl SellApproval for UpstoxAccount {
    fn approvals<'a>(
        &'a self,
        session: &'a BrokerSession,
        _today: Date,
    ) -> Call<'a, Approvals, ReadError> {
        Box::pin(async move {
            let user = self.read(&session.token, PROFILE_PATH).await?;
            let told = |name: &str| user["data"][name].as_bool();
            Ok(Approvals {
                needed: approval::needed(&[told("poa"), told("ddpi")]),
                ..Approvals::default()
            })
        })
    }
}

impl crate::loss_exit::LossExits for UpstoxAccount {}

impl KeptReads for UpstoxAccount {
    fn kept<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Kept>, ReadError> {
        Box::pin(async move {
            let answer = self.read(&session.token, mapping::GTT_BOOK_PATH).await?;
            Ok(kept::flat(reads::book(&answer, reads::kept)?))
        })
    }
}

impl AccountReads for UpstoxAccount {
    fn funds<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Funds, ReadError> {
        Box::pin(async move { reads::funds(&self.read(&session.token, FUNDS_PATH).await?) })
    }

    fn holdings<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Holding>, ReadError> {
        Box::pin(async move {
            let answer = self.read(&session.token, HOLDINGS_PATH).await?;
            reads::book(&answer, reads::holding)
        })
    }

    fn positions<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Position>, ReadError> {
        Box::pin(async move {
            let answer = self.read(&session.token, mapping::POSITIONS_PATH).await?;
            let mut book = reads::book(&answer, reads::position)?;
            let mtf = self
                .read(&session.token, mapping::MTF_POSITIONS_PATH)
                .await
                .and_then(|answer| reads::book(&answer, reads::position));
            match mtf {
                Ok(mtf) => {
                    let before = book.rows.len() + book.unread.len();
                    book.rows.extend(mtf.rows);
                    book.unread
                        .extend(mtf.unread.into_iter().map(|unread| Unread {
                            row: unread.row.map(|row| row + before),
                            ..unread
                        }));
                }
                Err(ReadError::SignInNeeded) => return Err(ReadError::SignInNeeded),
                // An account whose MTF positions cannot be read still shows
                // the others, marked as not the whole of it.
                Err(_) => book.unread.push(Unread {
                    row: None,
                    field: "mtf_positions",
                }),
            }
            Ok(book)
        })
    }

    fn orders<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<OrderRow>, ReadError> {
        Box::pin(async move {
            let answer = self.read(&session.token, mapping::ORDER_BOOK_PATH).await?;
            reads::book(&answer, reads::order)
        })
    }

    fn trades<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Trade>, ReadError> {
        Box::pin(async move {
            let answer = self.read(&session.token, TRADES_PATH).await?;
            reads::book(&answer, reads::trade)
        })
    }
}
