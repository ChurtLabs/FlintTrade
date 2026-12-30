//! Signing in to Dhan and reading the account.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::accounts::book::{Book, Funds, Holding, OrderRow, Position, Trade, Unread};
use flinttrade_core::accounts::today::{Greek, Price};
use flinttrade_core::brokers::dhan::{from_dhan_exchange, to_dhan_product, to_dhan_side};
use flinttrade_core::brokers::{Broker, is_uncounted};
use flinttrade_core::ist::IstDateTime;
use reqwest::Method;
use rust_decimal::Decimal;
use serde_json::{Number, Value, json};
use time::format_description::BorrowedFormatItem;
use time::macros::format_description;
use time::{Date, Duration, OffsetDateTime, PrimitiveDateTime};

use super::adapter::{FOREVER_PATH, SUPER_PATH};
use super::client::{AppAsk, CALL_LIMIT, Client, DhanWire, Failed};
use super::reads;
use crate::account::{
    AccountReads, BasketMargin, Call, IndexContracts, MarginFor, MarketReads, OrderReads, ReadError,
};
use crate::approval::{ApprovalPage, ApprovalWay, Approvals, SellApproval, ToApprove};
use crate::kept::{self, Kept, KeptReads};
use crate::loss_exit::{LossExit, LossExits};
use crate::news::{Bell, OrderNews, hear, socket_of};
use crate::number::{json_number, parse_decimal};
use crate::row;
use crate::secret::AccessToken;
use crate::signin::{BrokerSession, BrokerSignIn, Field, Given, SignInError, Step, Way, required};
use crate::transport::encode;

const API: &str = "https://api.dhan.co";
const SIGN_IN: &str = "https://auth.dhan.co";
/// Where Dhan says that an order changed.
const NEWS: &str = "wss://api-order-update.dhan.co";

const PROFILE_PATH: &str = "/v2/profile";
const FUNDS_PATH: &str = "/v2/fundlimit";
pub(super) const POSITIONS_PATH: &str = "/v2/positions";
pub(super) const ORDERS_PATH: &str = "/v2/orders";
const TRADES_PATH: &str = "/v2/trades";
const PIN_PATH: &str = "/v2/edis/tpin";
const APPROVAL_PATH: &str = "/v2/edis/bulkform";
const APPROVED_PATH: &str = "/v2/edis/inquire/ALL";
const LOSS_EXIT_PATH: &str = "/v2/pnlExit";
const PRICE_PATH: &str = "/v2/marketfeed/ltp";
const MARGIN_PATH: &str = "/v2/margincalculator";
const BASKET_MARGIN_PATH: &str = "/v2/margincalculator/multi";
/// Orders in one question of the second.
const MOST_LEGS: usize = 10;

/// The longest any of Dhan's tokens is good for.
const TOKEN_LASTS: Duration = Duration::hours(24);
/// The most instruments in one price question.
const MOST_PRICES: usize = 1_000;

/// How the sign-in answer writes a token's end, on the clock in India.
const EXPIRY: &[BorrowedFormatItem<'_>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second][optional [.[subsecond]]]");
/// How the profile writes it.
const VALIDITY: &[BorrowedFormatItem<'_>] =
    format_description!("[day]/[month]/[year] [hour]:[minute]");

const WAYS: &[Way] = &[
    Way {
        code: "browser",
        fields: &[
            Field {
                name: "client_id",
                hidden: false,
                once: false,
            },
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

/// Dhan's sign-in and account reads.
///
/// Two ways in: Dhan's own page, with the person's client id and their app's
/// key and secret, or a token made on Dhan's site and pasted. Either lasts at
/// most a day. The page sends the person back to the address registered with
/// that app with a token id and nothing else, no `state`
/// ([`BrokerSignIn::returns_state`]).
#[derive(Debug, Clone)]
pub struct DhanAccount {
    client: Client,
    api: String,
    sign_in: String,
    news: String,
}

/// The moment `text` names on the clock in India.
fn moment(text: Option<&Value>, format: &[BorrowedFormatItem<'_>]) -> Option<OffsetDateTime> {
    let at = PrimitiveDateTime::parse(text?.as_str()?.trim(), format).ok()?;
    Some(IstDateTime::new(at.date(), at.time()).as_offset())
}

/// The text `name` of an answer; `None` when it is absent or blank.
fn text(answer: &Value, name: &str) -> Option<String> {
    let text = answer.get(name)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Dhan's segment and security id in an instrument key such as
/// `NSE_EQ|1333`.
fn instrument(key: &str) -> Result<(&str, u64), ReadError> {
    key.split_once('|')
        .and_then(|(segment, id)| Some((segment, id.parse().ok()?)))
        .ok_or(ReadError::Unsupported)
}

impl DhanAccount {
    /// Over the address `base` for both of Dhan's sites.
    ///
    /// # Errors
    ///
    /// When the HTTP client cannot be made.
    pub fn new(base: &str) -> Result<Self, reqwest::Error> {
        Self::over(base, base, &socket_of(base))
    }

    /// Over Dhan's own addresses.
    ///
    /// # Errors
    ///
    /// When the HTTP client cannot be made.
    pub fn live() -> Result<Self, reqwest::Error> {
        Self::over(API, SIGN_IN, NEWS)
    }

    fn over(api: &str, sign_in: &str, news: &str) -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: Client::new(CALL_LIMIT)?,
            api: api.to_owned(),
            sign_in: sign_in.to_owned(),
            news: news.to_owned(),
        })
    }

    /// The same, giving each answer up after `limit`.
    ///
    /// # Errors
    ///
    /// When the HTTP client cannot be made.
    pub fn within(self, limit: std::time::Duration) -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: Client::new(limit)?,
            ..self
        })
    }

    /// A session's calls, to write orders through a
    /// [`DhanAdapter`](super::DhanAdapter).
    #[must_use]
    pub fn wire(&self, session: &BrokerSession) -> DhanWire {
        DhanWire {
            client: self.client.clone(),
            api: self.api.clone(),
            user_id: session.user_id.clone(),
            token: AccessToken::new(session.token.expose_secret().to_owned()),
        }
    }

    async fn read(&self, session: &BrokerSession, path: &str) -> Result<Value, ReadError> {
        let answer = self.wire(session).call(Method::GET, path, None).await;
        answer.map_err(|failed| failed.read_error())
    }

    /// Asks one of Dhan's questions that take a body. It is never an order.
    async fn ask(
        &self,
        session: &BrokerSession,
        path: &str,
        body: &Value,
    ) -> Result<Value, ReadError> {
        let wire = self.wire(session);
        let answer = wire.call(Method::POST, path, Some(body)).await;
        answer.map_err(|failed| failed.read_error())
    }

    async fn list(&self, session: &BrokerSession, path: &str) -> Result<Vec<Value>, ReadError> {
        let rows = self.wire(session).list(path).await;
        rows.map_err(|failed| failed.read_error())
    }

    async fn shares(&self, session: &BrokerSession) -> Result<Vec<Value>, ReadError> {
        let rows = self.wire(session).holdings().await;
        rows.map_err(|failed| failed.read_error())
    }

    /// Asks Dhan for a consent and gives the page the person allows it on.
    /// It signs nobody in, so no answer is a plain failure too.
    async fn open(&self, given: &Given) -> Result<Step, SignInError> {
        let refused = |broker_code| SignInError::Refused { broker_code };
        let client_id = required(given, "client_id")?;
        let key = required(given, "api_key")?;
        let secret = required(given, "api_secret")?;
        let url = format!(
            "{}/app/generate-consent?client_id={}",
            self.sign_in,
            encode(client_id)
        );
        let answer = self
            .client
            .as_app(AppAsk::Consent(&url), key, secret)
            .await
            .map_err(|failed| refused(failed.code()))?;
        let consent = text(&answer, "consentAppId")
            .filter(|_| answer["status"] == "success")
            .ok_or_else(|| refused("no_consent".to_owned()))?;
        Ok(Step::Open {
            url: format!(
                "{}/login/consentApp-login?consentAppId={}",
                self.sign_in,
                encode(&consent)
            ),
        })
    }

    /// Exchanges the single-use token id for the day's token.
    async fn exchange(
        &self,
        given: &Given,
        token_id: &str,
        now: OffsetDateTime,
    ) -> Result<BrokerSession, SignInError> {
        let url = format!(
            "{}/app/consumeApp-consent?tokenId={}",
            self.sign_in,
            encode(token_id)
        );
        let (key, secret) = (required(given, "api_key")?, required(given, "api_secret")?);
        let answer = self
            .client
            .as_app(AppAsk::Token(&url), key, secret)
            .await
            .map_err(|failed| match failed {
                Failed::Refused { status, .. } if (400..500).contains(&status) && status != 408 => {
                    SignInError::Refused {
                        broker_code: failed.code(),
                    }
                }
                _ => SignInError::Unknown,
            })?;
        // From here on the id is spent, so a bad answer is an unknown one.
        let needed = |name| text(&answer, name).ok_or(SignInError::Unknown);
        let longest = now + TOKEN_LASTS;
        Ok(BrokerSession {
            user_id: needed("dhanClientId")?,
            token: AccessToken::new(needed("accessToken")?),
            read_only: false,
            expires_at: moment(answer.get("expiryTime"), EXPIRY)
                .map_or(longest, |ends| ends.min(longest)),
        })
    }

    /// Signs in with a pasted token by asking Dhan whose it is and when it
    /// ends.
    async fn paste(
        &self,
        given: &Given,
        now: OffsetDateTime,
    ) -> Result<BrokerSession, SignInError> {
        let token = AccessToken::new(required(given, "access_token")?.to_owned());
        let url = format!("{}{PROFILE_PATH}", self.api);
        let refused = |failed: Failed| SignInError::Refused {
            broker_code: failed.code(),
        };
        let profile = self
            .client
            .call(Method::GET, &url, None, &token, None)
            .await
            .map_err(|failed| match failed.read_error() {
                ReadError::SignInNeeded => SignInError::BadToken,
                _ => refused(failed),
            })?;
        let (Some(user_id), Some(expires_at)) = (
            text(&profile, "dhanClientId"),
            moment(profile.get("tokenValidity"), VALIDITY),
        ) else {
            return Err(refused(Failed::Unreadable));
        };
        if expires_at <= now {
            return Err(SignInError::Expired);
        }
        Ok(BrokerSession {
            user_id,
            token,
            read_only: false,
            expires_at,
        })
    }
}

impl BrokerSignIn for DhanAccount {
    fn broker(&self) -> Broker {
        Broker::Dhan
    }

    fn ways(&self) -> &'static [Way] {
        WAYS
    }

    fn returns_state(&self) -> bool {
        false
    }

    fn begin<'a>(
        &'a self,
        way: &'a str,
        given: &'a Given,
        _redirect: &'a str,
        _state: &'a str,
        now: OffsetDateTime,
    ) -> Call<'a, Step, SignInError> {
        Box::pin(async move {
            match way {
                "browser" => self.open(given).await,
                "token" => self.paste(given, now).await.map(Step::Done),
                _ => Err(SignInError::UnknownWay),
            }
        })
    }

    fn finish<'a>(
        &'a self,
        way: &'a str,
        given: &'a Given,
        _redirect: &'a str,
        returned: &'a [(String, String)],
        now: OffsetDateTime,
    ) -> Call<'a, BrokerSession, SignInError> {
        Box::pin(async move {
            if way != "browser" {
                return Err(SignInError::UnknownWay);
            }
            let token_id = returned
                .iter()
                .find(|(name, id)| name == "tokenId" && !id.trim().is_empty())
                .map(|(_, id)| id.trim())
                .ok_or(SignInError::Cancelled)?;
            self.exchange(given, token_id, now).await
        })
    }
}

impl AccountReads for DhanAccount {
    fn funds<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Funds, ReadError> {
        Box::pin(async move {
            let answer = self.read(session, FUNDS_PATH).await?;
            reads::funds(&answer).map_err(|_| ReadError::Unreadable)
        })
    }

    fn holdings<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Holding>, ReadError> {
        Box::pin(async move { Ok(reads::held(&self.shares(session).await?)) })
    }

    fn positions<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Position>, ReadError> {
        Box::pin(async move {
            let rows = self.list(session, POSITIONS_PATH).await?;
            let mut book = row::book(&rows, reads::position);
            // Margin-funded shares are with the holdings. Dhan does not say
            // whether they can be in both lists, so one that is in both is
            // counted once and told.
            let funded = self
                .shares(session)
                .await
                .map(|shares| row::book(&shares, reads::mtf));
            let mut whole = false;
            match funded {
                Ok(funded) => {
                    whole = funded.is_whole();
                    for share in funded.rows.into_iter().flatten() {
                        let twice = book.rows.iter().any(|row| {
                            row.product == share.product && row.instrument == share.instrument
                        });
                        if twice {
                            whole = false;
                        } else {
                            book.rows.push(share);
                        }
                    }
                }
                Err(ReadError::SignInNeeded) => return Err(ReadError::SignInNeeded),
                Err(_) => {}
            }
            if !whole {
                book.unread.push(Unread {
                    row: None,
                    field: "mtf_positions",
                });
            }
            Ok(book)
        })
    }

    fn orders<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<OrderRow>, ReadError> {
        Box::pin(async move {
            let rows = self.list(session, ORDERS_PATH).await?;
            Ok(row::book(&rows, reads::order))
        })
    }

    fn trades<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Trade>, ReadError> {
        Box::pin(async move {
            let rows = self.list(session, TRADES_PATH).await?;
            Ok(row::book(&rows, reads::trade))
        })
    }
}

impl MarketReads for DhanAccount {
    /// Live prices come only from Upstox so far.
    fn index_contracts<'a>(
        &'a self,
        _session: &'a BrokerSession,
        _underlying: &'a str,
        _today: Date,
    ) -> Call<'a, IndexContracts, ReadError> {
        Box::pin(async { Err(ReadError::Unsupported) })
    }
}

impl KeptReads for DhanAccount {
    fn kept<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Kept>, ReadError> {
        Box::pin(async move {
            let rows = self.list(session, FOREVER_PATH).await?;
            let mut book = kept::one_each(kept::flat(row::book(&rows, reads::kept)));
            let rows = self.list(session, SUPER_PATH).await?;
            let with_entry = kept::flat(row::book(&rows, reads::with_entry));
            book.rows.extend(with_entry.rows);
            book.unread.extend(with_entry.unread);
            Ok(book)
        })
    }
}

/// An amount in what Dhan has set; `None` for none, or for a zero.
fn amount(answer: &Value, name: &str) -> Result<Option<Decimal>, ReadError> {
    let amount = match answer.get(name) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(text)) => parse_decimal(text),
        Some(Value::Number(number)) => parse_decimal(&number.to_string()),
        Some(_) => None,
    };
    let amount = amount.ok_or(ReadError::Unreadable)?;
    Ok(Some(amount.abs()).filter(|amount| !amount.is_zero()))
}

impl LossExits for DhanAccount {
    fn loss_exit<'a>(
        &'a self,
        session: &'a BrokerSession,
    ) -> Call<'a, Option<LossExit>, ReadError> {
        Box::pin(async move {
            let answer = match self.read(session, LOSS_EXIT_PATH).await? {
                Value::Null => return Ok(None),
                answer @ Value::Object(_) => answer,
                _ => return Err(ReadError::Unreadable),
            };
            let set = LossExit {
                loss: amount(&answer, "loss")?,
                profit: amount(&answer, "profit")?,
            };
            match text(&answer, "pnlExitStatus").as_deref() {
                Some("ACTIVE") => Ok(Some(set)),
                Some("INACTIVE" | "DISABLED") => Ok(None),
                None if set.loss.is_none() && set.profit.is_none() => Ok(None),
                _ => Err(ReadError::Unreadable),
            }
        })
    }

    fn set_loss_exit<'a>(
        &'a self,
        session: &'a BrokerSession,
        loss: Decimal,
    ) -> Call<'a, (), ReadError> {
        Box::pin(async move {
            // What Dhan does with a profit of zero is not documented, so none
            // is named. `INTRADAY` is what its app covers: intraday and
            // derivatives, not delivery.
            let number: Result<Number, _> = json_number(loss).parse();
            let body = json!({
                "dhanClientId": session.user_id,
                "lossValue": number.map_err(|_| ReadError::Unsupported)?,
                "productType": ["INTRADAY"],
                "enableKillSwitch": false,
            });
            let answer = self.ask(session, LOSS_EXIT_PATH, &body).await?;
            match text(&answer, "pnlExitStatus").as_deref() {
                Some("ACTIVE") => Ok(()),
                _ => Err(ReadError::Unreadable),
            }
        })
    }

    fn end_loss_exit<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, (), ReadError> {
        Box::pin(async move {
            let wire = self.wire(session);
            let ended = wire.call(Method::DELETE, LOSS_EXIT_PATH, None).await;
            ended.map(|_| ()).map_err(|failed| failed.read_error())
        })
    }
}

impl SellApproval for DhanAccount {
    fn approvals<'a>(
        &'a self,
        session: &'a BrokerSession,
        _today: Date,
    ) -> Call<'a, Approvals, ReadError> {
        Box::pin(async move {
            // Dhan shows the answer for one share, and not whether `ALL`
            // gives a list of them.
            let rows = match self.read(session, APPROVED_PATH).await? {
                Value::Array(rows) => rows,
                row @ Value::Object(_) => vec![row],
                _ => return Err(ReadError::Unreadable),
            };
            Ok(Approvals {
                needed: None,
                way: ApprovalWay::Page,
                pin: true,
                shares: Some(row::book(&rows, reads::approved)),
            })
        })
    }

    fn send_pin<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, (), ReadError> {
        Box::pin(async move { self.read(session, PIN_PATH).await.map(|_| ()) })
    }

    /// Dhan's form approves each share asked for; it takes no quantity.
    fn approval_page<'a>(
        &'a self,
        session: &'a BrokerSession,
        shares: &'a [ToApprove],
    ) -> Call<'a, ApprovalPage, ReadError> {
        Box::pin(async move {
            let isins: Vec<&str> = shares.iter().map(|share| share.isin.as_str()).collect();
            let body = json!({
                "isin": isins,
                "exchange": "ALL",
                "segment": "EQ",
                "bulk": isins.len() > 1,
            });
            let answer = self.ask(session, APPROVAL_PATH, &body).await?;
            let form = answer.get("edisFormHtml").and_then(Value::as_str);
            // Dhan escapes the page inside the text; its own SDK drops the
            // backslashes.
            let form = form.unwrap_or_default();
            let form = ["\\n", "\\r", "\\t"]
                .iter()
                .fold(form.to_owned(), |form, gap| form.replace(gap, " "))
                .replace('\\', "");
            if form.trim().is_empty() {
                return Err(ReadError::Unreadable);
            }
            Ok(ApprovalPage::Html(form))
        })
    }
}

impl OrderNews for DhanAccount {
    fn listen<'a>(&'a self, session: &'a BrokerSession, bell: Bell) -> Call<'a, (), ReadError> {
        let hello = json!({
            "LoginReq": {
                "MsgCode": 42,
                "ClientId": session.user_id,
                "Token": session.token.expose_secret(),
            },
            "UserType": "SELF",
        });
        Box::pin(hear(
            self.news.as_str(),
            hello.to_string(),
            about_an_order,
            bell,
        ))
    }
}

/// Dhan puts the order under `Data`.
fn about_an_order(text: &str) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|said| said.get("Data").is_some())
}

/// `order` as Dhan's margin calculators take it.
fn margin_order(order: &MarginFor) -> Result<Value, ReadError> {
    let (segment, id) = instrument(&order.instrument)?;
    let exchange = from_dhan_exchange(segment).map_err(|_| ReadError::Unsupported)?;
    if is_uncounted(exchange) {
        return Err(ReadError::Unsupported);
    }
    let mut asked = json!({
        "exchangeSegment": segment,
        "transactionType": to_dhan_side(order.side),
        "quantity": order.units,
        "productType": to_dhan_product(order.product),
        "securityId": id.to_string(),
    });
    if let Some(price) = order.price {
        let price: Number = json_number(price)
            .parse()
            .map_err(|_| ReadError::Unsupported)?;
        asked["price"] = Value::Number(price);
    }
    Ok(asked)
}

impl OrderReads for DhanAccount {
    /// These need Dhan's paid data plan; without it Dhan refuses.
    fn prices<'a>(
        &'a self,
        session: &'a BrokerSession,
        instruments: &'a [String],
    ) -> Call<'a, BTreeMap<String, Price>, ReadError> {
        Box::pin(async move {
            let asked: BTreeSet<(&str, u64)> = instruments
                .iter()
                .map(|key| instrument(key))
                .collect::<Result<_, _>>()?;
            let asked: Vec<_> = asked.into_iter().collect();
            let mut prices = BTreeMap::new();
            for some in asked.chunks(MOST_PRICES) {
                let mut body: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
                for (segment, id) in some {
                    body.entry(segment).or_default().push(*id);
                }
                let answer = self.ask(session, PRICE_PATH, &json!(body)).await?;
                let data = answer.get("data").ok_or(ReadError::Unreadable)?;
                for (segment, id) in some {
                    if let Some(quote) = data.get(*segment).and_then(|ids| ids.get(id.to_string()))
                        && let Some(price) =
                            reads::price(quote).map_err(|_| ReadError::Unreadable)?
                    {
                        prices.insert(format!("{segment}|{id}"), price);
                    }
                }
            }
            Ok(prices)
        })
    }

    /// Dhan gives Greeks with a whole option chain only, and does not say
    /// what they are of, so they are not used.
    fn greeks<'a>(
        &'a self,
        _session: &'a BrokerSession,
        options: &'a [String],
    ) -> Call<'a, BTreeMap<String, Greek>, ReadError> {
        Box::pin(async move {
            if options.is_empty() {
                Ok(BTreeMap::new())
            } else {
                Err(ReadError::Unsupported)
            }
        })
    }

    fn margin<'a>(
        &'a self,
        session: &'a BrokerSession,
        order: &'a MarginFor,
    ) -> Call<'a, Decimal, ReadError> {
        Box::pin(async move {
            let mut asked = margin_order(order)?;
            asked["dhanClientId"] = json!(session.user_id);
            let answer = self.ask(session, MARGIN_PATH, &asked).await?;
            reads::margin(&answer).map_err(|_| ReadError::Unreadable)
        })
    }

    fn most_in_basket(&self) -> usize {
        MOST_LEGS
    }

    /// Dhan says what the hedge saves only in its SDK's shape of the answer,
    /// which its own pages do not have, so that figure is left out.
    fn basket_margin<'a>(
        &'a self,
        session: &'a BrokerSession,
        orders: &'a [MarginFor],
    ) -> Call<'a, BasketMargin, ReadError> {
        Box::pin(async move {
            let legs: Vec<Value> = orders.iter().map(margin_order).collect::<Result<_, _>>()?;
            let asked = json!({
                "dhanClientId": session.user_id,
                "includePosition": false,
                "includeOrder": false,
                "scripList": legs,
            });
            let answer = self.ask(session, BASKET_MARGIN_PATH, &asked).await?;
            let together = reads::basket_margin(&answer).map_err(|_| ReadError::Unreadable)?;
            Ok(BasketMargin {
                together,
                apart: None,
            })
        })
    }
}
