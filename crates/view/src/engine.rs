//! The engine's local HTTP API, as a client reads it until the app is one
//! process.
//!
//! Until Phase 10 the engine is Flask behind the temporary Rust host on
//! `127.0.0.1:5100`. The desk reads it over that loopback HTTP API with the
//! same session the React terminal uses; the web client will reuse these
//! shapes through the gateway. Every type here is what a route answers,
//! field for field, recorded from the real handlers in
//! `crates/view/tests/vectors/engine/` by
//! `scripts/record_view_vectors/engine_routes.py`.
//!
//! The answers are read, never trusted: every field the engine may leave
//! out is optional, an unknown status reads as [`Condition::Unknown`], and
//! fields this crate does not know are ignored. Measurements (gigabytes,
//! percentages, milliseconds) are `f64`, as the engine sends them. Money
//! (rupees and prices: [`JournalFill`], [`AuditEvent`] and the Practice
//! account's funds, positions and orders) arrives as floats too, but is read
//! exactly into a [`Decimal`] on arrival through its shortest text
//! ([`flinttrade_core::journal::money::wire`]), so no float reaches a sum.
//!
//! The data routes ([`TickStatus`], [`StoreSummary`], [`DatasetCatalogue`])
//! read what the engine keeps; the catalogue's scope, which names the
//! session's principal, is not read.
//!
//! The broker routes ([`BrokerCatalogue`], [`VaultAccounts`],
//! [`AccountStatusPage`], [`RateLimits`]) carry no credential: the catalogue
//! names the fields each login method asks for, and those are not read
//! here at all, nor are its setup notes for broker MCP servers.
//!
//! The live price routes ([`route::PRICE_STREAM`], [`PriceEvent`],
//! [`PriceInstruments`]) are the engine host's own: it runs the broker's
//! market data connection with the account's access token, which never
//! leaves the engine, and streams FlintTrade's common price model:
//! instruments by FlintTrade's exchange and token (`NFO:35000`), prices as
//! exact decimal text, IST times. [`SseReader`] splits the stream's bytes
//! into events with no input or output of its own.
//!
//! The automation routes ([`StrategyList`], [`StrategyLog`],
//! [`RunnerList`], [`JobList`], [`ScanAlertList`]) are read only: what was
//! uploaded and how its process is doing, the in-process runners, the
//! scheduled jobs and the scan alerts. Nothing here starts, stops, pauses,
//! arms or changes any of them. An uploaded strategy's process id and log
//! path are not read.
//!
//! The evaluation routes ([`Ping`], [`Experiment`], [`Trial`], [`Adoption`])
//! are read only: the decision model's state and whether a Live
//! qualification record exists, then a model run, its trials and an
//! adoption, each by its exact id, because the engine keeps no list of
//! them. Nothing here trains, grades, qualifies or adopts. Digests, the
//! data scope's principal, grants and protection ids are not read.
//!
//! The evaluation lists and checks ([`ExperimentPage`], [`AdoptionPage`],
//! [`RetrainingPage`], [`ModelFilePage`], [`LiveQualification`]) are read
//! only too: model runs and adoptions newest first a page at a time, the
//! signal retraining attempts the engine holds, whether each saved model's
//! ONNX copy and manifest are beside it and check out, and the Live
//! qualification record the engine holds. No path is read.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use serde::{Deserialize, Serialize};

use crate::company::{PriceBand, Surveillance};

/// The routes a client reads, as paths on the engine's address.
pub mod route {
    /// Process liveness; public, and answers nothing about the account.
    pub const ALIVE: &str = "/healthz";
    /// Whether an account is set up, locked out, and uses an authenticator;
    /// public, read before a session exists.
    pub const AUTH_STATUS: &str = "/v1/auth/status";
    /// Signing in with the account password (and authenticator code): mints
    /// the session. The same route the React terminal signs in with.
    pub const SIGN_IN: &str = "/v1/auth/login";
    /// Retires the presented session at once.
    pub const SIGN_OUT: &str = "/v1/auth/logout";
    /// Goes to Live with the account's PIN (POST `{"pin": ...}`): ends the
    /// presented session and answers with a Live one. Refused with 403
    /// `totp_required` until the account has a confirmed authenticator, and
    /// with 409 `pin_not_set` when it has no PIN. The API key can't use it.
    pub const GO_LIVE: &str = "/v1/auth/live";
    /// Goes back to Practice (POST `{"mode": "practice"}`): ends the
    /// presented session and answers with a Practice one.
    pub const GO_PRACTICE: &str = "/v1/auth/mode";
    /// Changes the account's password (POST `{"password", "new_password"}`,
    /// with the `totp_code` of an authenticator in use). Every session ends;
    /// the answer is a new one in the mode of the one that asked.
    pub const CHANGE_PASSWORD: &str = "/v1/auth/password";
    /// Sets the account's PIN (POST `{"password", "pin"}`).
    pub const SET_PIN: &str = "/v1/auth/pin/set";
    /// Makes a new authenticator secret and new backup codes (POST
    /// `{"password": ...}`, with the `totp_code` of the one in use). Not in
    /// use until its first code is confirmed.
    pub const NEW_AUTHENTICATOR: &str = "/v1/auth/setup/regenerate-2fa";
    /// Confirms the authenticator with a code from it (POST
    /// `{"totp_code": ...}`).
    pub const CONFIRM_AUTHENTICATOR: &str = "/v1/auth/totp/enable";
    /// Makes the operator's account when there is none (POST): a name, an
    /// email address, a password and a PIN. Public, and refused (409) once
    /// an account exists. Answers with a session that can finish setup.
    pub const SETUP: &str = "/v1/auth/setup";
    /// Opens the credential vault with a new secret while setup is
    /// unfinished (POST). A secret already kept is left alone.
    pub const SETUP_VAULT: &str = "/v1/auth/setup/vault";
    /// Carries on an unfinished setup with the account's password (POST).
    pub const SETUP_RESUME: &str = "/v1/auth/setup/resume";
    /// Marks setup finished (POST). Refused (409) while the vault is shut.
    pub const SETUP_COMPLETE: &str = "/v1/auth/setup/complete";
    /// The engine's health: brokers, storage, and the host's disk, memory,
    /// processor, graphics card and network. Needs a session. Answers 503
    /// with the same body when anything is degraded.
    pub const HEALTH: &str = "/api/v1/health";
    /// Order latency by broker. Needs a session.
    pub const LATENCY: &str = "/api/v1/latency/stats";
    /// The newest ten entries of the operator's action log: sign-ins, mode
    /// changes, the kill switch. Needs a session with `admin.audit.read`.
    pub const ACTION_LOG: &str = "/v1/audit/log?per_page=10";
    /// The newest ten events of today's order and safety audit (IST). Needs a
    /// session with `admin.audit.read`.
    pub const ORDER_AUDIT: &str = "/v1/audit/events?limit=10";
    /// The fills the engine journalled over a range of IST days, oldest
    /// first, at most [`JOURNAL_LIMIT`]. Needs a session. See
    /// [`journal_fills`] for the query.
    pub const JOURNAL_FILLS: &str = "/api/v1/trades/journal";
    /// The most fills one read returns: the route's own cap.
    pub const JOURNAL_LIMIT: u32 = 1000;
    /// One IST day's note, read with GET and saved with PUT (`{"content":
    /// ...}`; empty content removes it). Needs a session. The note is the
    /// only thing a client writes through these routes, and it is not an
    /// order. See [`journal_note`].
    pub const JOURNAL_NOTE: &str = "/api/v1/journal/notes/";

    /// The native broker catalogue: each broker FlintTrade has an adapter
    /// for, whether sign-in to it is open, its login methods and its SDK.
    /// Needs a session. Reads nothing from a broker.
    pub const BROKER_CATALOGUE: &str = "/api/v1/native/brokers";
    /// The broker accounts in the credential vault, with each one's session
    /// state. Never a credential. Needs a session; answers 503 when the
    /// vault is not open.
    pub const BROKER_ACCOUNTS: &str = "/api/v1/native/accounts";
    /// Asks the engine for a broker's own sign-in page (POST). Needs an
    /// operator session with `admin.accounts.write`; the broker sends the
    /// person back to the engine, never to a client.
    pub const BROKER_PAGE: &str = "/api/v1/native/oauth/start";
    /// The last part of a broker account's feed instruments route: the
    /// Upstox instrument keys of an index, its nearest future and its
    /// nearest option expiry, for the desk's live prices. Needs an operator
    /// session with `admin.accounts.read`; refuses other brokers, other
    /// indices and a signed-out account. See [`feed_instruments`]. The desk
    /// reads [`PRICE_INSTRUMENTS`] instead, which names the same
    /// instruments by FlintTrade's ids.
    pub const FEED_INSTRUMENTS: &str = "feed-instruments";
    /// Live prices for one broker account's instruments, as server-sent
    /// events of [`super::PriceEvent`], from the engine host's own market
    /// data connection. Needs an operator session with
    /// `admin.accounts.read` that the account's ACL lists. See
    /// [`price_stream`].
    pub const PRICE_STREAM: &str = "/api/v1/prices/stream";
    /// An index's instruments for live prices (the index, its nearest
    /// future, its nearest option expiry's calls and puts), by FlintTrade's
    /// ids. The same session as [`PRICE_STREAM`]. See [`price_instruments`].
    pub const PRICE_INSTRUMENTS: &str = "/api/v1/prices/instruments";
    /// Shares listed on NSE and BSE, by FlintTrade's ids: the ones named
    /// ([`price_shares`]) or those a text finds ([`find_shares`]). The same
    /// session as [`PRICE_STREAM`], and no broker account: the list is the
    /// same for every one. Answers with [`super::PriceShares`].
    pub const PRICE_SHARES: &str = "/api/v1/prices/shares";
    /// The contracts MCX lists: answers [`super::PriceCommodities`] with no
    /// broker account.
    pub const PRICE_COMMODITIES: &str = "/api/v1/prices/commodities";
    /// NSE's currency futures, in the same words.
    pub const PRICE_CURRENCIES: &str = "/api/v1/prices/currencies";
    /// Delta Exchange India's perpetual futures and their prices
    /// ([`price_crypto`]): answers [`crate::crypto::CryptoTable`] with no
    /// broker account.
    pub const PRICE_CRYPTO: &str = "/api/v1/prices/crypto";
    /// Its options on one coin that expire on one day
    /// ([`price_crypto_options`]): answers
    /// [`crate::crypto_options::OptionTable`].
    pub const PRICE_CRYPTO_OPTIONS: &str = "/api/v1/prices/crypto-options";
    /// The most shares one [`price_shares`] names.
    pub const PRICE_SHARES_MOST: usize = 100;
    /// An instrument's past candles ([`price_history`]): at most 31 days of
    /// one-minute ones or 3,660 of daily ones. The same session as
    /// [`PRICE_STREAM`], and no broker account. Answers with
    /// [`super::PriceHistory`].
    pub const PRICE_HISTORY: &str = "/api/v1/prices/history";
    /// A company's result figures ([`price_results`]), from an Upstox
    /// account that is signed in. The same session as [`PRICE_STREAM`], as
    /// for the next two. Answers with
    /// [`CompanyResults`](crate::company::CompanyResults).
    pub const PRICE_RESULTS: &str = "/api/v1/prices/results";
    /// What NSE told of a company ([`price_events`]): at most 31 days, and
    /// a first ask can take most of a minute. Answers with
    /// [`CompanyEvents`](crate::company::CompanyEvents).
    pub const PRICE_EVENTS: &str = "/api/v1/prices/events";
    /// What is coming for every company ([`price_calendar`]): at most 92
    /// days, and as slow as [`PRICE_EVENTS`] on a first ask. Answers with
    /// [`Calendar`](crate::dates::Calendar).
    pub const PRICE_CALENDAR: &str = "/api/v1/prices/calendar";
    /// How large each company on NSE is and its sector, from NSE's own
    /// files: a full session, and a first ask can take some seconds. Answers
    /// with [`Companies`](crate::company::Companies).
    pub const PRICE_COMPANIES: &str = "/api/v1/prices/companies";
    /// The days an index's or share's futures and options expired on, or the
    /// contracts of one of them ([`price_expired`]), from an Upstox account
    /// with its Plus plan. Answers with
    /// [`ExpiredDays`](crate::past::ExpiredDays) or
    /// [`ExpiredContracts`](crate::past::ExpiredContracts).
    pub const PRICE_EXPIRED: &str = "/api/v1/prices/expired";
    /// What a broker says it charged ([`journal_charges`]). Answers with
    /// [`BrokerCharges`](crate::broker_charges::BrokerCharges).
    pub const JOURNAL_CHARGES: &str = "/api/v1/journal/charges";
    /// Companies going public ([`price_ipos`]), from an Upstox account that
    /// is signed in. Answers with [`IpoList`](crate::dates::IpoList).
    pub const PRICE_IPOS: &str = "/api/v1/prices/ipos";
    /// One of them with its dates ([`price_ipo`]). Answers with
    /// [`Ipo`](crate::dates::Ipo).
    pub const PRICE_IPO: &str = "/api/v1/prices/ipo";
    /// How much of an NSE share's trading was delivered
    /// ([`price_delivery`]): at most 31 days, as slow as
    /// [`PRICE_EVENTS`]. Answers with
    /// [`DeliveryDays`](crate::company::DeliveryDays).
    pub const PRICE_DELIVERY: &str = "/api/v1/prices/delivery";
    /// NSE's shares ranked by their live prices ([`price_scan`]), from an
    /// Upstox account that is signed in. The prices are at most 15 seconds
    /// old, so asking more often gives the same ones. Answers with
    /// [`ScanList`](crate::scanner::ScanList).
    pub const PRICE_SCAN: &str = "/api/v1/prices/scan";
    /// What each share's future stands above the share
    /// ([`price_arbitrage`]), from an Upstox account that is signed in, as
    /// fresh as [`PRICE_SCAN`]. Answers with
    /// [`ArbitrageTable`](crate::arbitrage::ArbitrageTable).
    pub const PRICE_ARBITRAGE: &str = "/api/v1/prices/arbitrage";
    /// How the whole market stands: live from an Upstox account that is
    /// signed in, or else NSE's last close. As fresh as [`PRICE_SCAN`]. The
    /// same session as [`PRICE_STREAM`], as for the next three. Answers with
    /// [`MarketNow`](crate::market::MarketNow).
    pub const PRICE_MARKET: &str = "/api/v1/prices/market";
    /// What the funds did with shares, and who holds the open futures and
    /// options. Answers with [`Funds`](crate::market::Funds).
    pub const PRICE_FUNDS: &str = "/api/v1/prices/funds";
    /// News of NSE shares ([`price_news`]), from an Upstox account that is
    /// signed in. Answers with [`News`](crate::market::News).
    pub const PRICE_NEWS: &str = "/api/v1/prices/news";
    /// Who owns a company by quarter ([`price_holders`]), from an Upstox
    /// account that is signed in. Answers with
    /// [`Owners`](crate::company::Owners).
    pub const PRICE_HOLDERS: &str = "/api/v1/prices/holders";
    /// What was bought and sold at each price today ([`price_flow`]), counted
    /// while the instrument's five levels stream: a full session; 404
    /// `no_flow_yet` before that. Answers with
    /// [`FlowRead`](crate::flow::FlowRead).
    pub const PRICE_FLOW: &str = "/api/v1/prices/flow";
    /// Today's morning brief, or null: a full session. Answers with
    /// [`KeptBrief`](crate::brief::KeptBrief).
    pub const BRIEF: &str = "/api/v1/brief";
    /// Writes the brief's question for at most
    /// [`SHARES`](crate::brief::SHARES) NSE shares. A first ask can take most
    /// of a minute. Answers with
    /// [`BriefQuestion`](crate::brief::BriefQuestion).
    pub const BRIEF_QUESTION: &str = "/api/v1/brief/question";
    /// Hands the model's whole answer back. Answers as [`BRIEF`]. It reaches
    /// no order, and nothing acts on what is kept.
    pub const BRIEF_ANSWER: &str = "/api/v1/brief/answer";
    /// The most instruments one [`PRICE_STREAM`] asks for, whatever their
    /// detail. It is below the fewest keys one Upstox connection holds in
    /// any one mode while more than one mode is in use (1500 in `full`),
    /// so one stream alone never breaks the broker's per-mode limits.
    pub const PRICE_STREAM_MOST: usize = 500;
    /// Each broker account's sign-in state and the counts over them, as
    /// the Accounts screen read it. Needs a session.
    pub const ACCOUNT_STATUS: &str = "/api/v1/accounts/status";
    /// The live per-broker API rate limits, in requests a second. Needs a
    /// session. Answers a bare document (`{"status", "limits"}`), not an
    /// [`super::Answer`].
    pub const RATE_LIMITS: &str = "/v1/rate-limits";
    /// The tick recorder's state: whether it records, its counters and the
    /// symbols it captures. Needs a session. Reads nothing from a broker.
    pub const TICK_STATUS: &str = "/api/v1/data/ticks/status";
    /// The price recorder: read with GET, turned on or off or given more
    /// room with PUT. Needs the session of the person at the screen.
    pub const RECORDER: &str = "/api/v1/data/recorder";
    /// The local price store's tables: bars, symbols and the first and last
    /// bar in each. Needs a session; answers 500 when the store cannot be
    /// read. Downloads nothing.
    pub const STORE_SUMMARY: &str = "/v1/historify/bars/summary";
    /// The recorded datasets this session may read, with their coverage,
    /// beside the native feeds that are not open yet. Needs a session.
    /// Acquires nothing.
    pub const DATASETS: &str = "/api/v1/data/datasets";

    /// The strategies the operator uploaded, with each one's process state.
    /// Needs a session; answers 503 when the engine runs no strategy
    /// runner. Starts nothing.
    pub const STRATEGIES: &str = "/api/v1/strategies";
    /// The user's saved strategies, every version of each; a new one is
    /// posted here. Saving never starts one. An engine without them has no
    /// such path.
    pub const STRATEGY_FILES: &str = "/api/v1/strategy-files";
    /// Tests of a strategy on past prices: one is posted here, runs in the
    /// background and is read by its number. None reaches an order.
    pub const STRATEGY_TESTS: &str = "/api/v1/strategy-tests";
    /// The overnight run, which tests saved strategies while the markets are
    /// closed: read with GET, its settings replaced with PUT. It reaches no
    /// order and changes no strategy.
    pub const OVERNIGHT: &str = "/api/v1/overnight";
    /// Ends tonight's run.
    pub const OVERNIGHT_STOP: &str = "/api/v1/overnight/stop";
    /// The reports kept, the newest first.
    pub const OVERNIGHT_REPORTS: &str = "/api/v1/overnight/reports";
    /// The optional download that testing a script unchanged needs.
    pub const STRATEGY_TESTS_PYTHON: &str = "/api/v1/strategy-tests/python";
    /// The ready strategies, each with what came of its test
    /// ([`crate::ready`]).
    pub const READY_STRATEGIES: &str = "/api/v1/strategy-tests/ready";
    /// A test of an option strategy of several legs is posted here, and read
    /// and stopped as every other ([`crate::option_test`]).
    pub const OPTION_TESTS: &str = "/api/v1/strategy-tests/options";
    /// The same for the wheel.
    pub const WHEEL_TESTS: &str = "/api/v1/strategy-tests/wheel";
    /// Saved strategies at work on the Practice account: one is posted here,
    /// and all are read here. None can reach a Live account.
    pub const STRATEGY_RUNS: &str = "/api/v1/strategy-runs";
    /// The encrypted backups of the workspace. Each act on them is posted to
    /// a path under this one and answers as a read does.
    pub const BACKUPS: &str = "/v1/backups";
    /// A Live account's orders the broker gave no clear answer to (POST, with
    /// the account). Needs a Live session; nothing is sent to the broker but
    /// a read. The Python has no such route.
    pub const UNCLEAR_ORDERS: &str = "/api/v1/orders/unclear";
    /// A person's word on what became of one of them, as [`UNCLEAR_ORDERS`].
    pub const SETTLE_ORDER: &str = "/api/v1/orders/settle";
    /// A Live account's orders with a stop or a target attached that are not
    /// done yet, as [`UNCLEAR_ORDERS`].
    pub const BRACKETS: &str = "/api/v1/orders/brackets";
    /// What the broker keeps for a Live account for days, and how each open
    /// position is covered, as [`UNCLEAR_ORDERS`]. Rust engine only.
    pub const KEPT_EXITS: &str = "/api/v1/orders/kept-exits";
    /// Leaves a stop, a target or both with the broker for days (POST).
    pub const KEPT_EXIT: &str = "/api/v1/orders/kept-exit";
    /// Cancels one the broker keeps (POST).
    pub const KEPT_EXIT_CANCEL: &str = "/api/v1/orders/kept-exit-cancel";
    /// The broker's own daily loss exit on a Live account: how it is, or to
    /// turn it on or off (POST). Rust engine only.
    pub const LOSS_EXIT: &str = "/api/v1/orders/loss-exit";
    /// One stop for a group of Practice positions: the groups (GET), and one
    /// more (POST).
    pub const GROUP_STOPS: &str = "/api/v1/group-stops";
    /// Where Practice positions close by themselves: the exits set
    /// ([`crate::position_exits::PositionExits`]), and one more (POST).
    pub const POSITION_EXITS: &str = "/api/v1/position-exits";
    /// Price alerts, at any hour: the list
    /// ([`crate::price_alerts::PriceAlertList`]), and one more (POST).
    pub const PRICE_ALERTS: &str = "/api/v1/price-alerts";
    /// Takes one off the list (POST).
    pub const PRICE_ALERT_REMOVE: &str = "/api/v1/price-alerts/remove";
    /// New versions of FlintTrade, as [`BACKUPS`].
    pub const UPDATES: &str = "/v1/updates";
    /// What "Delete everything" deletes, as [`BACKUPS`].
    pub const ERASE: &str = "/v1/erase";
    /// Problem and crash reports, as [`BACKUPS`].
    pub const REPORTS: &str = "/v1/reports";
    /// This computer's internet address, and the ones registered with brokers.
    pub const ADDRESS: &str = "/v1/address";
    /// The AI providers, the AI of each job and this computer
    /// ([`crate::ai_models::AiModels`]). Changes are posted below it, and
    /// each answers as this does. Only on the computer itself.
    pub const AI_MODELS: &str = "/v1/ai/models";
    /// Connects a provider: `provider`, and its `key` or `address`.
    pub const AI_CONNECT: &str = "/v1/ai/models/connect";
    /// Forgets a provider's key and address: `provider`.
    pub const AI_DISCONNECT: &str = "/v1/ai/models/disconnect";
    /// The models of a `provider` ([`crate::ai_models::AiModelList`]).
    pub const AI_LIST: &str = "/v1/ai/models/list";
    /// Gives a `job` (`chooser`, `reader` or `helper`) to a `provider`'s `model`, once
    /// it gave one good answer; without a provider, to Unsloth Studio again.
    pub const AI_SEAT: &str = "/v1/ai/models/job";
    /// Accepts the warning shown for the chooser: `provider`, `code` and
    /// `read_on`.
    pub const AI_ACCEPT: &str = "/v1/ai/models/accept";
    /// Asks the reader: `rules`, `question`, `schema` and `max_tokens`
    /// ([`crate::ai_models::AiAnswer`]).
    pub const AI_READ: &str = "/v1/ai/models/read";
    /// Asks the helper, as [`AI_READ`], with who it goes `to`
    /// ([`crate::helper::AiTo`]) as the person was told.
    pub const AI_HELP: &str = "/v1/ai/models/help";
    /// What the AIs remember ([`crate::helper::AiMemory`]). Each change
    /// below answers as this does.
    pub const AI_MEMORY: &str = "/v1/ai/memory";
    /// Adds a note: `text`, and `from_ai` when its words were an AI's.
    pub const AI_MEMORY_ADD: &str = "/v1/ai/memory/add";
    /// Forgets a note: `id`.
    pub const AI_MEMORY_FORGET: &str = "/v1/ai/memory/forget";
    /// The user's documents ([`crate::helper::AiDocuments`]). Each change
    /// below answers as this does.
    pub const AI_DOCUMENTS: &str = "/v1/ai/documents";
    /// Keeps a copy of a document: `name` and `text`.
    pub const AI_DOCUMENTS_ADD: &str = "/v1/ai/documents/add";
    /// Removes the copy: `id`.
    pub const AI_DOCUMENTS_REMOVE: &str = "/v1/ai/documents/remove";
    /// The passages of the documents and the lessons that fit a `question`
    /// (a list of [`crate::helper::AiPassage`]). Asks no AI.
    pub const AI_DOCUMENTS_SEARCH: &str = "/v1/ai/documents/search";
    /// What orders cost before they are sent. Posted
    /// a [`crate::charges::ChargeQuestion`]; asks no broker and holds nothing back.
    pub const CHARGES_ESTIMATE: &str = "/v1/charges/estimate";
    /// The brokerage in use for one account, whose selector follows
    /// (`upstox:main`).
    pub const CHARGES_ACCOUNT: &str = "/v1/charges/account/";
    /// Sets the user's own brokerage. Posted `account`, `segment` and one or
    /// more of `flat`, `pct`, `minimum` and `per_lot`; answers as
    /// [`CHARGES_ACCOUNT`] does.
    pub const CHARGES_RATE: &str = "/v1/charges/rate";
    /// Goes back to the broker's own brokerage. Posted `account` and
    /// `segment`; answers as [`CHARGES_ACCOUNT`] does.
    pub const CHARGES_RATE_BACK: &str = "/v1/charges/rate/back";
    /// The most log lines one read returns.
    pub const STRATEGY_LOG_LINES: u32 = 100;
    /// The strategies registered with the engine's in-process scheduler, with
    /// ticks seen and whether each is quarantined. Needs a session.
    pub const STRATEGY_RUNNERS: &str = "/api/v1/backtest/strategies/running";
    /// The scheduled jobs: each one's state, runs, failures and last run.
    /// Needs a session. `/<name>/pause` and `/<name>/resume` (POST) hold one
    /// and let it go on.
    pub const SCHEDULED_JOBS: &str = "/api/v1/cron/jobs";
    /// The strategies that start and stop on a schedule
    /// ([`super::ScheduleList`]); one more (POST), and `/<id>` to change
    /// (PUT) or remove (DELETE) one. Practice only. An engine with Python
    /// has none.
    pub const SCHEDULES: &str = "/api/v1/automation/schedules";
    /// What automation told the user, the newest first
    /// ([`super::AutomationNotices`]). An engine with Python has none.
    pub const AUTOMATION_NOTICES: &str = "/api/v1/automation/notices";

    /// How `day` went ([`super::DayReport`]). An engine with Python has
    /// none.
    #[must_use]
    pub fn day_report(day: time::Date) -> String {
        format!("/api/v1/automation/report?day={}", iso_date(day))
    }
    /// The saved scans that notify on new matches. Needs a session; answers
    /// 503 when their store is not open. Never places an order.
    pub const SCAN_ALERTS: &str = "/v1/scan-alerts";
    /// One IST day's order and safety audit, a page at a time. Needs a
    /// session with `admin.audit.read`. See [`audit_page`].
    pub const AUDIT_EVENTS: &str = "/v1/audit/events";
    /// The events one page of [`AUDIT_EVENTS`] holds.
    pub const AUDIT_PAGE: u32 = 50;

    /// The session's own status: the mode its signed claim carries, whether
    /// Live is unlocked on it, and the engine's kill switch, among other
    /// sections a client does not read. Needs a session. The same claim the
    /// order routes read, so it is how a client knows the session is
    /// Practice. Changes nothing.
    pub const OPERATOR_STATUS: &str = "/api/v1/operator/status";
    /// The engine's one route that places an order, Practice and Live alike:
    /// it decides by the session's signed mode claim and refuses a mode
    /// header that disagrees with it. Needs a session. The desk sends
    /// Practice orders here and nothing else.
    pub const ORDER_PLACE: &str = "/api/v1/orders/place";
    /// Places one Live order with its stop-loss, its target or, where the
    /// broker takes them in one order, both. Needs an unlocked Live session:
    /// Practice takes none.
    pub const ORDER_BRACKET: &str = "/api/v1/orders/bracket";
    /// Places a share and its own future, one bought and one sold, both or
    /// neither. Practice only: no broker takes two orders as one.
    pub const ORDER_PAIR: &str = "/api/v1/orders/pair";
    /// Closes a future or option and opens the same one at a later expiry,
    /// both or neither. Practice only, as [`ORDER_PAIR`].
    pub const ORDER_ROLL: &str = "/api/v1/orders/roll";
    /// The later expiries of a contract ([`crate::position_exits::LaterExpiries`]):
    /// a read, and no order.
    pub const ROLL_EXPIRIES: &str = "/api/v1/orders/roll-expiries";
    /// Cancels one order that has not filled, in Practice or at the broker,
    /// by the session's mode as [`ORDER_PLACE`] does. Needs a session.
    pub const ORDER_CANCEL: &str = "/api/v1/orders/cancel";
    /// The Practice account's funds: capital, margin, realised P&L. Needs a
    /// session; answers 503 when the engine runs no Practice sandbox. Reads
    /// the sandbox only, never a broker account.
    pub const PRACTICE_FUNDS: &str = "/v1/sandbox/funds";
    /// Changes the money Practice starts with (POST
    /// `{"starting_capital": "500000"}`). Needs a Practice session.
    pub const PRACTICE_MONEY: &str = "/v1/sandbox/config";
    /// Clears the Practice account (POST `{"confirm": true}`). Needs a
    /// Practice session.
    pub const PRACTICE_START_AGAIN: &str = "/v1/sandbox/reset";
    /// The open Practice positions. Needs a session; 503 as above.
    pub const PRACTICE_POSITIONS: &str = "/v1/sandbox/positions";
    /// Today's Practice orders (IST), newest first. Needs a session; 503 as
    /// above.
    pub const PRACTICE_ORDERS: &str = "/v1/sandbox/orders";

    /// FlintTrade's own order limits, read with GET and changed with PUT
    /// (`{"pin": ..., "limits": {...}}`), answered by the Rust order routes.
    /// Needs a session. An engine without those routes has no such path.
    pub const ORDER_LIMITS: &str = "/api/v1/safety/limits";
    /// Pauses new orders on one Live account, or lets them in again.
    pub const ACCOUNT_PAUSES: &str = "/api/v1/safety/account-pauses";
    /// The kill switch, one for Practice and Live: whether it is on (GET),
    /// pressed with POST (`{"action": "stop"}` or `"close"`) and turned off
    /// with DELETE (`{"pin": ...}`). The Rust order routes answer the read;
    /// an engine without them answers 405 to it.
    pub const KILL_SWITCH: &str = "/api/v1/safety/kill-switch";

    /// The decision model's connection to Unsloth Studio, for AI's orders:
    /// how it stands (GET), handed over with PUT (`{"address": ...,
    /// "model": ..., "created_key": ...}`) and taken back with DELETE. An
    /// engine without the Rust order routes has no such path.
    pub const DECISION_STUDIO: &str = "/api/v1/decision-model/studio";

    /// AI's Live permission: the one given last (GET), given with PUT
    /// (`{"pin": ..., "ai": ..., "broker": ..., "account_id": ...,
    /// "until": "2026-12-31"}`) and ended with DELETE. Needs a session.
    /// Answered by the Rust order routes only.
    pub const AI_PERMISSION: &str = "/api/v1/safety/ai-permission";

    /// The engine's Practice agent: where it is and what it holds. Needs a
    /// Practice session.
    pub const AGENT_STATUS: &str = "/api/v1/ai/agent/status";
    /// Starts it with POST and what it may do ([`crate::agent::AgentStart`]);
    /// answers 202, 403 while it is switched off in the workspace, and 409
    /// while it runs or a Practice position or order is open.
    pub const AGENT_START: &str = "/api/v1/ai/agent/start";
    /// Stops it with POST; it closes what it holds.
    pub const AGENT_STOP: &str = "/api/v1/ai/agent/stop";
    /// Its last runs, newest first.
    pub const AGENT_RUNS: &str = "/api/v1/ai/agent/practice/runs";
    /// The entries one page of a run's record holds, the most the engine
    /// gives.
    pub const AGENT_EVENTS_PAGE: usize = 1000;

    /// The entries of `run`'s record after place `after`, oldest first.
    #[must_use]
    pub fn agent_events(run: &str, after: u64) -> String {
        format!(
            "{AGENT_RUNS}/{}/events?after={after}&limit={AGENT_EVENTS_PAGE}",
            query_text(run)
        )
    }

    /// The engine's liveness with the decision model's state: Practice and
    /// Live, why it is not ready, and whether a Live qualification record
    /// exists. Public. Starts and changes nothing.
    pub const PING: &str = "/api/v1/ping";
    /// One model run's record and its trials, read by its exact id. The
    /// engine keeps no list. Needs a session that owns the run's data scope:
    /// 403 otherwise, 400 for an id it does not hold.
    pub const EXPERIMENTS: &str = "/api/v1/backtest/experiments";
    /// One trial of a model run, read by its exact id: a backtest's metrics
    /// or a graded forward test. 403 and 400 as [`EXPERIMENTS`].
    pub const TRIALS: &str = "/api/v1/backtest/trials";
    /// One adoption of a model into a run, read by its exact id: what was
    /// asked, the qualification it rested on and what the run was bound to.
    /// Needs a session; 404 for an id it does not hold, 503 when the engine
    /// runs no adoption owner. Adopts nothing.
    pub const ADOPTIONS: &str = "/api/v1/backtest/adoptions";
    /// The signal-model retraining attempts the engine holds since it
    /// started, newest first, a page at a time. Needs an operator session;
    /// 503 when retraining is not wired. Retrains nothing.
    pub const RETRAINING: &str = "/api/v1/backtest/evaluation/retraining";
    /// Each saved model and whether its ONNX copy and manifest are beside it
    /// and match, a page at a time. Needs an operator session. Writes
    /// nothing and gives no path.
    pub const MODEL_FILES: &str = "/api/v1/backtest/evaluation/model-files";
    /// The Live qualification record the engine holds, read without checking
    /// it again. Needs an operator session; 503 when the engine has no
    /// qualification owner. Qualifies nothing.
    pub const LIVE_QUALIFICATION: &str = "/api/v1/backtest/evaluation/live-qualification";
    /// The rows one page of an evaluation list asks for: the engine's own
    /// default.
    pub const EVALUATION_PAGE: u32 = 20;
    /// The most rows one page of an evaluation list may hold: the engine's
    /// own cap.
    pub const EVALUATION_MOST: u32 = 100;

    /// [`JOURNAL_FILLS`] for the IST days `start` to `end`, both included,
    /// for one strategy when given, at most [`JOURNAL_LIMIT`] fills, of the
    /// Practice account or of the brokers.
    #[must_use]
    pub fn journal_fills(
        kind: super::Traded,
        start: time::Date,
        end: time::Date,
        strategy: Option<&str>,
    ) -> String {
        let mut path = format!(
            "{JOURNAL_FILLS}?mode={}&start_date={}&end_date={}&limit={JOURNAL_LIMIT}",
            kind.code(),
            iso_date(start),
            iso_date(end)
        );
        if let Some(strategy) = strategy.map(str::trim).filter(|s| !s.is_empty()) {
            path.push_str("&strategy=");
            path.push_str(&query_text(strategy));
        }
        path
    }

    /// The last [`STRATEGY_LOG_LINES`] lines of one uploaded strategy's log.
    /// Answers 404 for a strategy the runner does not hold.
    #[must_use]
    pub fn strategy_log(strategy_id: &str) -> String {
        format!(
            "{STRATEGIES}/{}/logs?lines={STRATEGY_LOG_LINES}",
            query_text(strategy_id)
        )
    }

    /// [`AUDIT_EVENTS`] for one IST day, [`AUDIT_PAGE`] events from
    /// `offset`, newest first.
    #[must_use]
    pub fn audit_page(day: time::Date, offset: u64) -> String {
        format!(
            "{AUDIT_EVENTS}?date={}&limit={AUDIT_PAGE}&offset={offset}",
            iso_date(day)
        )
    }

    /// [`EXPERIMENTS`] for one model run.
    #[must_use]
    pub fn experiment(id: &str) -> String {
        format!("{EXPERIMENTS}/{}", query_text(id))
    }

    /// [`TRIALS`] for one trial.
    #[must_use]
    pub fn trial(id: &str) -> String {
        format!("{TRIALS}/{}", query_text(id))
    }

    /// [`ADOPTIONS`] for one adoption.
    #[must_use]
    pub fn adoption(id: &str) -> String {
        format!("{ADOPTIONS}/{}", query_text(id))
    }

    /// One page of a list route: `limit` rows from `offset`, newest first.
    #[must_use]
    pub fn page(list: &str, limit: u32, offset: u64) -> String {
        format!("{list}?limit={limit}&offset={offset}")
    }

    /// One saved strategy.
    #[must_use]
    pub fn strategy_file(id: i64) -> String {
        format!("{STRATEGY_FILES}/{id}")
    }

    /// Every version of a saved strategy.
    #[must_use]
    pub fn strategy_versions(id: i64) -> String {
        format!("{STRATEGY_FILES}/{id}/versions")
    }

    /// One version of a saved strategy.
    #[must_use]
    pub fn strategy_version(id: i64, number: i64) -> String {
        format!("{STRATEGY_FILES}/{id}/versions/{number}")
    }

    /// One test of a strategy.
    #[must_use]
    pub fn strategy_test(id: u64) -> String {
        format!("{STRATEGY_TESTS}/{id}")
    }

    /// One strategy at work, with its orders.
    #[must_use]
    pub fn strategy_run(id: u64) -> String {
        format!("{STRATEGY_RUNS}/{id}")
    }

    /// What a saved strategy has done on the Practice account so far
    /// ([`crate::strategy_record`]).
    #[must_use]
    pub fn strategy_record(id: i64) -> String {
        format!("{STRATEGY_RUNS}/record/{id}")
    }

    /// Stops one.
    #[must_use]
    pub fn strategy_run_stop(id: u64) -> String {
        format!("{STRATEGY_RUNS}/{id}/stop")
    }

    /// Brings a removed strategy back.
    #[must_use]
    pub fn strategy_restore(id: i64) -> String {
        format!("{STRATEGY_FILES}/{id}/restore")
    }

    /// [`JOURNAL_NOTE`] for one IST day.
    #[must_use]
    pub fn journal_note(day: time::Date) -> String {
        format!("{JOURNAL_NOTE}{}", iso_date(day))
    }

    /// [`PRICE_STREAM`] for one broker account, by its adapter and account
    /// ids, for `instruments` (FlintTrade's ids, `NFO:35000`) at `detail`
    /// (`last`, `greeks` or `depth`).
    #[must_use]
    pub fn price_stream(
        adapter: &str,
        account: &str,
        instruments: &[&str],
        detail: &str,
    ) -> String {
        let list: Vec<String> = instruments.iter().map(|id| query_text(id)).collect();
        format!(
            "{PRICE_STREAM}?account={}%2F{}&instruments={}&detail={}",
            query_text(adapter),
            query_text(account),
            list.join(","),
            query_text(detail)
        )
    }

    /// [`PRICE_STREAM`] with each instrument at its own detail: every one
    /// of `instruments` at `last`, those of `greeks` (the option chain's
    /// strikes) raised to `greeks` and those of `depth` (what a depth
    /// widget shows) to `depth`. `greeks` and `depth` name instruments of
    /// `instruments`; an empty list is left out of the query.
    #[must_use]
    pub fn price_stream_detailed(
        adapter: &str,
        account: &str,
        instruments: &[&str],
        greeks: &[&str],
        depth: &[&str],
    ) -> String {
        let list = |ids: &[&str]| -> String {
            ids.iter()
                .map(|id| query_text(id))
                .collect::<Vec<_>>()
                .join(",")
        };
        let mut path = price_stream(adapter, account, instruments, "last");
        for (name, ids) in [("greeks", greeks), ("depth", depth)] {
            if !ids.is_empty() {
                path.push('&');
                path.push_str(name);
                path.push('=');
                path.push_str(&list(ids));
            }
        }
        path
    }

    /// [`PRICE_INSTRUMENTS`] for one broker account and one index by its
    /// FlintTrade name (`NIFTY`).
    #[must_use]
    pub fn price_instruments(adapter: &str, account: &str, underlying: &str) -> String {
        format!(
            "{PRICE_INSTRUMENTS}?account={}%2F{}&underlying={}",
            query_text(adapter),
            query_text(account),
            query_text(underlying)
        )
    }

    /// [`price_instruments`] with the options of `expiry` in place of the
    /// nearest one's. An engine that does not know the ask gives the
    /// nearest, so look at the answer's expiry.
    #[must_use]
    pub fn price_instruments_on(
        adapter: &str,
        account: &str,
        underlying: &str,
        expiry: time::Date,
    ) -> String {
        let path = price_instruments(adapter, account, underlying);
        let (year, month, day) = (expiry.year(), u8::from(expiry.month()), expiry.day());
        format!("{path}&expiry={year:04}-{month:02}-{day:02}")
    }

    /// [`PRICE_SHARES`] for the shares named, each `EXCHANGE:SYMBOL`
    /// (`NSE:RELIANCE`), at most [`PRICE_SHARES_MOST`]. One the exchanges do
    /// not list is left out of the answer.
    #[must_use]
    pub fn price_shares(shares: &[String]) -> String {
        let list: Vec<String> = shares.iter().map(|s| query_text(s)).collect();
        format!("{PRICE_SHARES}?symbols={}", list.join(","))
    }

    /// [`PRICE_SHARES`] for the shares whose code or company `text` finds,
    /// the best first.
    #[must_use]
    pub fn find_shares(text: &str) -> String {
        format!("{PRICE_SHARES}?find={}", query_text(text))
    }

    /// [`PRICE_HISTORY`] for `instrument` (FlintTrade's id), its candles
    /// `interval` long (`1m` or `1d`), both days included.
    #[must_use]
    pub fn price_history(
        instrument: &str,
        interval: &str,
        from: time::Date,
        to: time::Date,
    ) -> String {
        format!(
            "{PRICE_HISTORY}?instrument={}&interval={interval}&from={from}&to={to}",
            query_text(instrument)
        )
    }

    /// [`PRICE_HISTORY`] for the expired `contract`, by what it was
    /// (`NFO:NIFTY:2026-11-24:26000:CE`).
    #[must_use]
    pub fn expired_history(
        contract: &str,
        interval: &str,
        from: time::Date,
        to: time::Date,
    ) -> String {
        format!(
            "{PRICE_HISTORY}?contract={}&interval={interval}&from={from}&to={to}",
            query_text(contract)
        )
    }

    /// [`PRICE_EXPIRED`] for `underlying` (`NFO:NIFTY`): its expiry days, or
    /// the contracts of `expiry`.
    #[must_use]
    pub fn price_expired(underlying: &str, expiry: Option<time::Date>) -> String {
        let on = query_text(underlying);
        match expiry {
            None => format!("{PRICE_EXPIRED}?underlying={on}"),
            Some(day) => format!("{PRICE_EXPIRED}?underlying={on}&expiry={day}"),
        }
    }

    /// [`JOURNAL_CHARGES`] for one broker account, both days included.
    #[must_use]
    pub fn journal_charges(
        adapter: &str,
        account: &str,
        start: time::Date,
        end: time::Date,
    ) -> String {
        format!(
            "{JOURNAL_CHARGES}?account={}&start_date={start}&end_date={end}",
            query_text(&format!("{adapter}/{account}"))
        )
    }

    /// [`PRICE_RESULTS`] for `share` (`NSE:RELIANCE`), a period `every`
    /// quarter or year, for the company with its subsidiaries.
    #[must_use]
    pub fn price_results(share: &str, every: crate::company::Every) -> String {
        format!(
            "{PRICE_RESULTS}?share={}&every={}&statement=consolidated",
            query_text(share),
            every.code()
        )
    }

    /// [`PRICE_HOLDERS`] for the company of `share` (`NSE:RELIANCE`).
    #[must_use]
    pub fn price_holders(share: &str) -> String {
        format!("{PRICE_HOLDERS}?share={}", query_text(share))
    }

    /// [`PRICE_NEWS`] for NSE's `symbols`, at most
    /// [`NEWS_SHARES`] of them.
    #[must_use]
    pub fn price_news(symbols: &[String]) -> String {
        format!("{PRICE_NEWS}?shares={}", query_text(&symbols.join(",")))
    }

    /// The most shares [`price_news`] may name.
    pub const NEWS_SHARES: usize = 30;

    /// [`PRICE_EVENTS`] for the company of NSE's `symbol`, both days
    /// included.
    #[must_use]
    pub fn price_events(symbol: &str, from: time::Date, to: time::Date) -> String {
        format!(
            "{PRICE_EVENTS}?symbol={}&from={from}&to={to}",
            query_text(symbol)
        )
    }

    /// [`PRICE_CALENDAR`] for the days asked, both included.
    #[must_use]
    pub fn price_calendar(from: time::Date, to: time::Date) -> String {
        format!("{PRICE_CALENDAR}?from={from}&to={to}")
    }

    /// [`PRICE_IPOS`] for those at `stage`.
    #[must_use]
    pub fn price_ipos(stage: crate::dates::Stage) -> String {
        format!("{PRICE_IPOS}?status={}", stage.code())
    }

    /// [`PRICE_IPO`] for the one with `id`.
    #[must_use]
    pub fn price_ipo(id: &str) -> String {
        format!("{PRICE_IPO}?id={}", query_text(id))
    }

    /// [`PRICE_DELIVERY`] for NSE's `symbol`, both days included.
    #[must_use]
    pub fn price_delivery(symbol: &str, from: time::Date, to: time::Date) -> String {
        format!(
            "{PRICE_DELIVERY}?symbol={}&from={from}&to={to}",
            query_text(symbol)
        )
    }

    /// [`PRICE_SCAN`] for `ask`.
    #[must_use]
    pub fn price_scan(ask: &crate::scanner::ScanAsk) -> String {
        let among = if ask.derivatives {
            "derivatives"
        } else {
            "all"
        };
        let mut path = format!(
            "{PRICE_SCAN}?list={}&among={among}&rows={}",
            ask.list.code(),
            ask.rows
        );
        for (name, limit) in [
            ("lowest_price", ask.limits.lowest),
            ("highest_price", ask.limits.highest),
            ("least_turnover", ask.limits.turnover),
        ] {
            if let Some(limit) = limit {
                path.push_str(&format!("&{name}={limit}"));
            }
        }
        path
    }

    /// [`PRICE_CRYPTO`], with the funding of the contract looked at.
    #[must_use]
    pub fn price_crypto(on: Option<&str>) -> String {
        on.map_or_else(
            || PRICE_CRYPTO.to_owned(),
            |symbol| format!("{PRICE_CRYPTO}?on={}", query_text(symbol)),
        )
    }

    /// [`PRICE_CRYPTO_OPTIONS`] on `coin` that expire on `expiry`; the first
    /// coin and the nearest day where they are not named.
    #[must_use]
    pub fn price_crypto_options(coin: Option<&str>, expiry: Option<time::Date>) -> String {
        let coin = coin.map(|coin| format!("coin={}", query_text(coin)));
        let expiry = expiry.map(|day| format!("expiry={day}"));
        let asked: Vec<String> = coin.into_iter().chain(expiry).collect();
        if asked.is_empty() {
            return PRICE_CRYPTO_OPTIONS.to_owned();
        }
        format!("{PRICE_CRYPTO_OPTIONS}?{}", asked.join("&"))
    }

    /// [`PRICE_FLOW`] of `instrument`: one `part` of it, by price in
    /// stretches of `every` minutes.
    #[must_use]
    pub fn price_flow(instrument: &str, part: crate::flow::Part, every: u8) -> String {
        format!(
            "{PRICE_FLOW}?instrument={}&part={}&every={every}",
            query_text(instrument),
            part.code()
        )
    }

    /// [`PRICE_ARBITRAGE`] at what `account` pays, for the futures that
    /// expire on `expiry` or the nearest ones.
    #[must_use]
    pub fn price_arbitrage(account: &str, expiry: Option<time::Date>) -> String {
        let mut path = format!("{PRICE_ARBITRAGE}?account={}", query_text(account));
        if let Some(day) = expiry {
            path.push_str(&format!("&expiry={day}"));
        }
        path
    }

    /// What one broker account holds: `funds`, `holdings` or `positions`
    /// after [`BROKER_ACCOUNTS`]. Needs an operator session with
    /// `admin.accounts.read`. The engine asks the broker; 409 with a
    /// [`super::ReadingRefused`] when that gives no answer to show.
    #[must_use]
    pub fn account_reading(adapter: &str, account: &str, reading: &str) -> String {
        format!(
            "{BROKER_ACCOUNTS}/{}/{}/{reading}",
            query_text(adapter),
            query_text(account)
        )
    }

    /// What changed on the accounts signed in while the engine was not
    /// looking. Same session as [`BROKER_ACCOUNTS`]; it asks no broker.
    pub const ACCOUNT_CHANGES: &str = "/api/v1/native/accounts/changes";
    /// The [`account_reading`] of what the broker has lent on margin-funded
    /// shares, as an estimate.
    pub const MTF_LOANS: &str = "mtf-loans";
    /// The [`account_reading`] of the shares the broker lends money to buy.
    pub const FUNDED_SHARES: &str = "funded-shares";
    /// What the broker would block for orders placed together (POST; as
    /// [`account_reading`]). Nothing is placed. Answers with
    /// [`BasketMargin`](crate::basket_margin::BasketMargin).
    pub const BASKET_MARGIN: &str = "basket-margin";
    /// The [`account_reading`] of which shares may be sold.
    pub const SELL_APPROVAL: &str = "approval";
    /// Has the depository send the person their TPIN; as [`account_reading`].
    pub const SELL_APPROVAL_PIN: &str = "approval/pin";
    /// The page to approve on; as [`account_reading`]. It sells nothing.
    pub const SELL_APPROVAL_PAGE: &str = "approval/page";
    /// Where the engine keeps such a page of its own.
    pub const APPROVAL_FORMS: &str = "/api/v1/native/accounts/approval/";

    /// One broker account, to remove it.
    #[must_use]
    pub fn broker_account(adapter: &str, account: &str) -> String {
        format!(
            "{BROKER_ACCOUNTS}/{}/{}",
            query_text(adapter),
            query_text(account)
        )
    }

    /// [`FEED_INSTRUMENTS`] for one broker account and one index by its
    /// FlintTrade name (`NIFTY`).
    #[must_use]
    pub fn feed_instruments(adapter: &str, account: &str, underlying: &str) -> String {
        format!(
            "{BROKER_ACCOUNTS}/{}/{}/{FEED_INSTRUMENTS}?underlying={}",
            query_text(adapter),
            query_text(account),
            query_text(underlying)
        )
    }

    /// `2026-12-16`.
    #[must_use]
    pub fn iso_date(day: time::Date) -> String {
        format!(
            "{:04}-{:02}-{:02}",
            day.year(),
            u8::from(day.month()),
            day.day()
        )
    }

    /// Text for a query value: unreserved characters as they are, every
    /// other byte as `%XX`.
    #[must_use]
    pub fn query_text(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for byte in text.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                out.push(char::from(byte));
            } else {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
        out
    }
}

/// A successful answer: `{"status": "success", "data": ...}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answer<T> {
    /// `success`.
    pub status: String,
    /// What was asked for.
    pub data: T,
}

/// What the host says for a part this version does not have, with a 503.
pub const NOT_IN_THIS_VERSION: &str = "This part of FlintTrade is not in this version yet";

/// A refusal: `{"status": "error", "message": "..."}`. The message is the
/// engine's own English, kept for the log; a client words the refusal from
/// the HTTP status, not from this text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    /// `error`.
    pub status: String,
    /// The engine's message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// A stable code, on the few refusals that carry one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// A broker account read's refusal: `{"error": "account_read_..."}`, a
/// stable code. A client words the refusal from the code and the HTTP
/// status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountReadRefusal {
    /// `account_read_unauthorised`, `account_read_invalid`,
    /// `account_read_unsupported` or `account_read_unavailable`.
    pub error: String,
}

/// [`route::feed_instruments`]'s answer, inside an [`Answer`] whose status
/// is `ok`: the Upstox instrument keys the desk's live prices subscribe to.
/// Keys are not secret; the answer carries no credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedInstruments {
    /// The index, by FlintTrade's name: `NIFTY`.
    pub underlying: String,
    /// The index itself.
    pub index: FeedKey,
    /// The nearest future on or after today.
    pub future: FeedFuture,
    /// The nearest option expiry on or after today, and its contracts.
    pub options: FeedOptions,
}

/// One instrument's Upstox key: `NSE_INDEX|Nifty 50`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedKey {
    /// The key.
    pub instrument_key: String,
}

/// The nearest future.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedFuture {
    /// Its key: `NSE_FO|49229`.
    pub instrument_key: String,
    /// Its expiry, `2026-12-29`.
    #[serde(with = "iso_day")]
    pub expiry: time::Date,
    /// Units in one lot of it, as the broker lists the contract: a
    /// Practice order is a whole number of these.
    pub lot_size: u32,
}

/// The nearest option expiry's contracts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedOptions {
    /// The expiry, `2026-12-22`.
    #[serde(with = "iso_day")]
    pub expiry: time::Date,
    /// Units in one lot of every contract on this expiry, as the broker
    /// lists them.
    pub lot_size: u32,
    /// One row a strike and kind, lowest strike first, the call before the
    /// put.
    pub contracts: Vec<FeedContract>,
}

/// One option contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedContract {
    /// The strike in rupees, as text: `25950`, `262.5`.
    pub strike: String,
    /// `CE` or `PE`.
    pub kind: String,
    /// Its key: `NSE_FO|50110`.
    pub instrument_key: String,
}

impl FeedContract {
    /// The strike in whole rupees, when it is one.
    #[must_use]
    pub fn strike_rupees(&self) -> Option<u32> {
        self.strike.parse().ok()
    }
}

/// `2026-12-22` both ways, for the feed instruments' expiries.
pub(crate) mod iso_day {
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    const FORMAT: &[time::format_description::BorrowedFormatItem<'_>] =
        time::macros::format_description!("[year]-[month]-[day]");

    pub fn serialize<S: Serializer>(day: &time::Date, s: S) -> Result<S::Ok, S::Error> {
        let text = day.format(FORMAT).map_err(serde::ser::Error::custom)?;
        s.serialize_str(&text)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<time::Date, D::Error> {
        let text = String::deserialize(d)?;
        time::Date::parse(&text, FORMAT).map_err(D::Error::custom)
    }
}

/// Why a broker account could not be read ([`route::account_reading`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadingRefused {
    /// The engine's code for it: `sign_in_needed`, `too_fast`,
    /// `maintenance`, `no_answer`, `unsupported`, or another.
    #[serde(default)]
    pub reason: Option<String>,
}

/// A list a broker gave: the rows the engine could read, and one entry for
/// each it could not.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountList<T> {
    /// The rows.
    pub rows: Vec<T>,
    /// What could not be read. A client only counts them.
    pub unread: Vec<serde_json::Value>,
}

/// An account's money for trading. A figure the broker does not give is
/// `None`, which a client says and never shows as zero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountFunds {
    /// Free to trade with now: cash and pledged margin together.
    pub available: Decimal,
    /// The cash part of it.
    #[serde(default)]
    pub cash: Option<Decimal>,
    /// The part of it that comes from pledged holdings.
    #[serde(default)]
    pub pledged: Option<Decimal>,
    /// Margin in use.
    #[serde(default)]
    pub used: Option<Decimal>,
    /// The part of the margin in use that funds MTF positions.
    #[serde(default)]
    pub used_for_mtf: Option<Decimal>,
    /// Cash at the start of the day.
    #[serde(default)]
    pub opening: Option<Decimal>,
    /// Added today.
    #[serde(default)]
    pub added: Option<Decimal>,
    /// Withdrawn today.
    #[serde(default)]
    pub withdrawn: Option<Decimal>,
    /// Margin all pledged holdings give after their haircut, used or not.
    #[serde(default)]
    pub margin_from_pledge: Option<Decimal>,
    /// Profit not settled yet, so not free to trade with.
    #[serde(default)]
    pub unsettled: Option<Decimal>,
    /// The currency these are in, where it is not the rupee.
    #[serde(default)]
    pub currency: Option<String>,
}

/// Shares or units held for delivery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountHolding {
    /// The broker's trading symbol.
    pub symbol: String,
    /// The exchange.
    pub exchange: String,
    /// The ISIN.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isin: Option<String>,
    /// How many are held: pledged ones and those on their way included.
    pub quantity: Decimal,
    /// Bought and not delivered yet.
    pub awaiting_delivery: Decimal,
    /// Pledged for margin.
    pub pledged: Decimal,
    /// What the broker takes off a pledged holding's value.
    #[serde(default)]
    pub haircut: Option<Decimal>,
    /// The average buying price.
    #[serde(default)]
    pub average_price: Option<Decimal>,
    /// The last traded price.
    #[serde(default)]
    pub last_price: Option<Decimal>,
    /// The previous close.
    #[serde(default)]
    pub close_price: Option<Decimal>,
    /// Profit or loss, as the broker works it out.
    #[serde(default)]
    pub pnl: Option<Decimal>,
}

/// A position at the broker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountPosition {
    /// The broker's trading symbol.
    pub symbol: String,
    /// FlintTrade's own symbol for it, which an order to close it goes by;
    /// `None` when the broker's daily file does not name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract: Option<String>,
    /// The exchange.
    pub exchange: String,
    /// The product: `MIS`, `NRML`, `CNC`, `MTF`.
    pub product: String,
    /// Net units: negative when short, zero when closed today.
    pub quantity: Decimal,
    /// The average price of the open units.
    #[serde(default)]
    pub average_price: Option<Decimal>,
    /// The last traded price.
    #[serde(default)]
    pub last_price: Option<Decimal>,
    /// Profit or loss booked.
    #[serde(default)]
    pub realised: Option<Decimal>,
    /// Profit or loss still open.
    #[serde(default)]
    pub unrealised: Option<Decimal>,
    /// Profit or loss in all, as the broker works it out.
    #[serde(default)]
    pub pnl: Option<Decimal>,
    /// The currency its figures are in, where it is not the rupee.
    #[serde(default)]
    pub currency: Option<String>,
}

impl AccountPosition {
    /// Whether these are shares bought partly with the broker's money.
    #[must_use]
    pub fn is_funded(&self) -> bool {
        self.product == "MTF" && self.quantity > Decimal::ZERO
    }
}

/// What the broker has lent on an account's margin-funded shares and what a
/// day of it costs, as the engine estimates it: no broker says either.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MtfLoans {
    /// What was paid for all of them; `None` when one can't be worked out,
    /// as for the next two.
    #[serde(default)]
    pub value: Option<Decimal>,
    /// The person's own part of it.
    #[serde(default)]
    pub own: Option<Decimal>,
    /// The broker's part.
    #[serde(default)]
    pub loan: Option<Decimal>,
    /// What a day of the loan costs, in rupees.
    #[serde(default)]
    pub interest_a_day: Option<Decimal>,
    /// Where the interest is from; `None` when the broker's rate depends on
    /// the plan.
    #[serde(default)]
    pub rate: Option<MtfRate>,
    /// Each position.
    pub positions: Vec<MtfLoan>,
}

/// Where a broker's MTF interest was read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MtfRate {
    /// The broker's page.
    pub source: String,
    /// The day FlintTrade's list was made from it.
    #[serde(with = "iso_day")]
    pub read_on: time::Date,
}

/// The loan on one margin-funded position.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MtfLoan {
    /// The exchange.
    pub exchange: String,
    /// The broker's trading symbol.
    pub symbol: String,
    /// The shares held.
    pub quantity: Decimal,
    /// What was paid for them.
    #[serde(default)]
    pub value: Option<Decimal>,
    /// The person's own part of it.
    #[serde(default)]
    pub own: Option<Decimal>,
    /// The broker's part.
    #[serde(default)]
    pub loan: Option<Decimal>,
    /// Why the loan isn't known, in the engine's code.
    #[serde(default)]
    pub reason: Option<String>,
}

/// The shares a broker lends money to buy (MTF), as its own list has them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FundedShares {
    /// The day the list is from, which need not be today.
    #[serde(with = "iso_day")]
    pub as_of: time::Date,
    /// The shares.
    pub shares: Vec<FundedShare>,
}

/// A share a broker lends money to buy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FundedShare {
    /// The exchange.
    pub exchange: String,
    /// The trading symbol.
    pub symbol: String,
}

/// An order of the day at the broker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountOrder {
    /// The broker's order id.
    pub order_id: String,
    /// The broker's trading symbol.
    pub symbol: String,
    /// The exchange.
    pub exchange: String,
    /// `BUY` or `SELL`.
    pub side: String,
    /// The product: `MIS`, `NRML`, `CNC`, `MTF`.
    pub product: String,
    /// `MARKET`, `LIMIT`, `SL` or `SL-M`.
    pub order_type: String,
    /// Units ordered.
    pub quantity: Decimal,
    /// Units filled.
    pub filled: Decimal,
    /// The limit price.
    #[serde(default)]
    pub price: Option<Decimal>,
    /// The trigger price.
    #[serde(default)]
    pub trigger_price: Option<Decimal>,
    /// The average price of the units filled.
    #[serde(default)]
    pub average_price: Option<Decimal>,
    /// The status; `None` when FlintTrade does not know the broker's, so it
    /// may still be working.
    #[serde(default)]
    pub status: Option<String>,
    /// The status in the broker's words.
    #[serde(default)]
    pub broker_status: String,
    /// The broker's reason, such as why it refused the order.
    #[serde(default)]
    pub message: Option<String>,
    /// When it was placed, as the broker writes it.
    #[serde(default)]
    pub placed_at: Option<String>,
}

/// [`route::PRICE_INSTRUMENTS`]'s answer, inside an [`Answer`] whose status
/// is `ok`: [`FeedInstruments`] with each instrument named by FlintTrade's
/// id (`NSE_INDEX:Nifty 50`, `NFO:49229`) instead of a broker's key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceInstruments {
    /// The index, by FlintTrade's name: `NIFTY`.
    pub underlying: String,
    /// The index itself.
    pub index: PriceInstrument,
    /// The nearest future on or after today.
    pub future: PriceFuture,
    /// The futures that end after it, nearest first. Empty from an engine
    /// that names only the nearest.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub later_futures: Vec<PriceFuture>,
    /// The nearest option expiry on or after today, and its contracts.
    pub options: PriceOptions,
}

/// One instrument by FlintTrade's id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceInstrument {
    /// `EXCHANGE:TOKEN`: `NSE_INDEX:Nifty 50`.
    pub instrument: String,
}

/// A future.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceFuture {
    /// `NFO:49229`.
    pub instrument: String,
    /// Its expiry, `2026-12-29`.
    #[serde(with = "iso_day")]
    pub expiry: time::Date,
    /// Units in one lot of it, as the broker lists the contract: a
    /// Practice order is a whole number of these.
    pub lot_size: u32,
    /// The step its prices move in, in rupees as text: `0.05`. `None` when
    /// it is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_step: Option<String>,
}

/// One option expiry's contracts: the nearest one's, unless another was
/// asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceOptions {
    /// The expiry, `2026-12-22`.
    #[serde(with = "iso_day")]
    pub expiry: time::Date,
    /// Units in one lot of every contract on this expiry, as the broker
    /// lists them.
    pub lot_size: u32,
    /// Every option expiry listed from today, nearest first. Empty from an
    /// engine that names only the nearest.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expiries: Vec<ListedDay>,
    /// One row a strike and kind, lowest strike first, the call before the
    /// put.
    pub contracts: Vec<PriceContract>,
}

/// [`route::PRICE_COMMODITIES`]'s answer, inside an [`Answer`] whose status is
/// `ok`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceCommodities {
    /// Today, `2026-12-30`.
    pub day: ListedDay,
    /// MCX's hours today; `None` while its holidays are not known.
    pub session: Option<CommoditySession>,
    /// The commodities, the most traded kinds first.
    pub commodities: Vec<ListedCommodity>,
}

/// MCX's hours on one day, `09:00`; both `None` on a day it does not trade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommoditySession {
    /// When it opens.
    pub opens: Option<String>,
    /// When it closes.
    pub closes: Option<String>,
}

/// One commodity and its futures.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedCommodity {
    /// Its code: `GOLDM`.
    pub code: String,
    /// Its name: `Gold Mini`.
    pub name: String,
    /// What one lot holds: `100 grams`.
    pub lot: String,
    /// What its price is for: `10 grams`.
    pub per: String,
    /// The price units in one lot: a lot is worth this many times the price.
    pub price_units: u32,
    /// About how much of a future's worth a broker blocks as margin, in
    /// percent.
    #[serde(default)]
    pub margin_pct: u32,
    /// Whether its futures end with the goods changing hands.
    pub delivers: bool,
    /// Its futures from today, nearest first.
    pub futures: Vec<CommodityFuture>,
    /// The nearest day its options expire; `None` when it has none.
    pub options: Option<ListedDay>,
}

/// One commodity future.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommodityFuture {
    /// `MCX:437994`.
    pub instrument: String,
    /// Its expiry.
    pub expiry: ListedDay,
    /// The last day to be in it: the trading day before its delivery days, or
    /// its expiry when it ends in money.
    pub last_day: ListedDay,
}

/// A day in a list, `2026-12-22`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ListedDay(#[serde(with = "iso_day")] pub time::Date);

/// One option contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceContract {
    /// The strike in rupees, as text: `25950`, `262.5`.
    pub strike: String,
    /// `CE` or `PE`.
    pub kind: String,
    /// `NFO:50110`.
    pub instrument: String,
    /// The step its prices move in, in rupees as text: `0.05`. `None` when
    /// it is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_step: Option<String>,
}

/// [`route::PRICE_SHARES`]'s answer, inside an [`Answer`] whose status is
/// `ok`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceShares {
    /// The shares, in the order asked for, or the best find first.
    pub shares: Vec<PriceShare>,
}

/// One listed share.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceShare {
    /// `NSE` or `BSE`.
    pub exchange: String,
    /// Its code there: `RELIANCE`.
    pub symbol: String,
    /// The company's name.
    pub company: String,
    /// FlintTrade's id for its live prices, `NSE:INE002A01018`.
    pub instrument: String,
    /// The step its prices move in, in rupees as text: `0.05`. `None` when
    /// it is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_step: Option<String>,
    /// Its price band today. `None` when no list says, as on BSE.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub band: Option<PriceBand>,
    /// The surveillance it is under today. `None` when no list says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surveillance: Option<Surveillance>,
}

/// [`route::PRICE_HISTORY`]'s answer, inside an [`Answer`] whose status is
/// `ok`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PriceHistory {
    /// The instrument, by FlintTrade's id, or an expired contract, by what
    /// it was.
    #[serde(alias = "contract")]
    pub instrument: String,
    /// Its finished candles, oldest first.
    pub candles: Vec<PastCandle>,
}

/// One past candle: when it opened, its open, high, low and close, its
/// volume and the open interest at its end. The last two are zero where there
/// are none, as an index has no open interest.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PastCandle(
    pub flinttrade_core::ist::IstDateTime,
    pub Decimal,
    pub Decimal,
    pub Decimal,
    pub Decimal,
    #[serde(deserialize_with = "or_zero")] pub Decimal,
    #[serde(deserialize_with = "or_zero")] pub Decimal,
);

fn or_zero<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Decimal, D::Error> {
    Option::<Decimal>::deserialize(from).map(Option::unwrap_or_default)
}

/// One message of [`route::PRICE_STREAM`]: the `data` of one server-sent
/// event, JSON tagged by `type`. A type this crate does not know reads as
/// [`PriceEvent::Unknown`], so a newer engine never breaks an older desk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PriceEvent {
    /// One instrument's prices.
    Quote(PriceQuote),
    /// The feed connection's state.
    Status(FeedStatus),
    /// An exchange's market status, as the broker sent it.
    Market(MarketState),
    /// A type this crate does not know.
    #[serde(other)]
    Unknown,
}

impl PriceEvent {
    /// Reads one event's `data`.
    ///
    /// # Errors
    ///
    /// The JSON error when `data` is not a price event.
    pub fn read(data: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(data)
    }

    /// The server-sent event name the engine gives it: the `type`.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Quote(_) => "quote",
            Self::Status(_) => "status",
            Self::Market(_) => "market",
            Self::Unknown => "unknown",
        }
    }
}

/// One instrument's prices: every price exact, every time IST. A field the
/// subscription's detail does not carry, or the broker has not sent yet, is
/// absent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PriceQuote {
    /// FlintTrade's id: `NFO:35000`.
    pub instrument: String,
    /// How much the engine subscribes it in: `last`, `greeks` or `depth`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// True for the last values the engine already held when the stream
    /// opened (or the broker's own snapshot), false for a live update.
    #[serde(default)]
    pub snapshot: bool,
    /// Last traded price, as decimal text: `"101.05"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_price: Option<Decimal>,
    /// Last traded quantity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_quantity: Option<u64>,
    /// When the last trade happened, IST.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_traded_at: Option<flinttrade_core::ist::IstDateTime>,
    /// Previous close, as decimal text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_close: Option<Decimal>,
    /// Volume traded today, cumulative.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<u64>,
    /// Open interest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_interest: Option<u64>,
    /// IV and the Greeks, for an option.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub greeks: Option<PriceGreeks>,
    /// Depth, best level first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depth: Vec<PriceLevel>,
}

/// IV and an option's Greeks, as the broker sends them; not money.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PriceGreeks {
    /// Implied volatility as a fraction, 0.134 for 13.4 %: what Upstox
    /// streams (its option chain request answers in percent).
    pub iv: f64,
    /// Delta.
    pub delta: f64,
    /// Gamma.
    pub gamma: f64,
    /// Theta.
    pub theta: f64,
    /// Vega.
    pub vega: f64,
}

/// One depth level; a side with no price has neither price nor quantity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceLevel {
    /// Bid price, as decimal text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bid_price: Option<Decimal>,
    /// Bid quantity.
    #[serde(default)]
    pub bid_quantity: u64,
    /// Ask price, as decimal text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_price: Option<Decimal>,
    /// Ask quantity.
    #[serde(default)]
    pub ask_quantity: u64,
}

/// The feed connection's state, sent when it changes and first on every
/// stream. Never carries a credential or a broker's error text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedStatus {
    /// Where the connection is.
    pub state: FeedState,
    /// Why it stopped, when [`FeedState::Stopped`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<StopReason>,
    /// Which reconnect attempt, when [`FeedState::Reconnecting`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
    /// When the market next opens, IST, when stopped for the market.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_open: Option<flinttrade_core::ist::IstDateTime>,
}

/// Where the feed connection is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedState {
    /// Opening.
    Connecting,
    /// Open: prices flow.
    Connected,
    /// Lost; the broker's client is trying again.
    Reconnecting,
    /// Not running: see [`StopReason`]. The last values stay on screen.
    Stopped,
    /// A state this crate does not know.
    #[serde(other)]
    Unknown,
}

/// Why the feed connection is not running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// The broker refused the account's sign-in: sign in to the broker
    /// again. The engine does not retry until it holds a new sign-in.
    SignInNeeded,
    /// The market is closed: no connection until it opens again.
    MarketClosed,
    /// The broker could not be reached; the engine tries again later.
    Unavailable,
    /// The desk's own session ended: sign in to FlintTrade again.
    SessionEnded,
    /// A reason this crate does not know.
    #[serde(other)]
    Unknown,
}

/// An exchange's market status from the broker's feed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarketState {
    /// FlintTrade's exchange code: `NFO`.
    pub exchange: String,
    /// `pre_open_start`, `pre_open_end`, `open`, `closed`, `closing_start`
    /// or `closing_end`.
    pub phase: String,
}

/// A price stream's refusal before it opens: `{"error": "..."}`.
/// `price_stream_invalid` (400) for a missing or unreadable account,
/// instrument or detail, `price_stream_over_limit` (409) when one broker
/// connection could not hold the instruments, and the account read codes
/// of [`AccountReadRefusal`] (401, 403, 409) from the session and account
/// checks.
pub type PriceStreamRefusal = AccountReadRefusal;

/// Splits a server-sent event stream into each event's `data`, with no input
/// or output of its own: give it bytes as they arrive, take whole events.
///
/// Lines may end in `\n`, `\r\n` or `\r`; `data` lines of one event are
/// joined with `\n`; comments (`: ...`, the engine's keep-alive) and the
/// `event`, `id` and `retry` fields are skipped. A line longer than
/// [`SseReader::MOST`] bytes ends the stream as broken.
#[derive(Debug, Clone, Default)]
pub struct SseReader {
    line: Vec<u8>,
    data: Option<String>,
    after_cr: bool,
    broken: bool,
}

impl SseReader {
    /// The longest line read, in bytes.
    pub const MOST: usize = 1 << 20;

    /// A reader at the start of a stream.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a line ran past [`Self::MOST`]; nothing more is read.
    #[must_use]
    pub const fn is_broken(&self) -> bool {
        self.broken
    }

    /// Reads `bytes` and returns the `data` of every event they complete.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut events = Vec::new();
        for &byte in bytes {
            if self.broken {
                break;
            }
            match byte {
                b'\n' if self.after_cr => self.after_cr = false,
                b'\n' | b'\r' => {
                    self.after_cr = byte == b'\r';
                    let line = std::mem::take(&mut self.line);
                    self.end_line(&line, &mut events);
                }
                _ => {
                    self.after_cr = false;
                    if self.line.len() >= Self::MOST {
                        self.broken = true;
                        self.line.clear();
                    } else {
                        self.line.push(byte);
                    }
                }
            }
        }
        events
    }

    fn end_line(&mut self, line: &[u8], events: &mut Vec<String>) {
        if line.is_empty() {
            if let Some(data) = self.data.take() {
                events.push(data);
            }
            return;
        }
        if line.first() == Some(&b':') {
            return;
        }
        let text = String::from_utf8_lossy(line);
        let (field, value) = text.split_once(':').unwrap_or((&text, ""));
        if field != "data" {
            return;
        }
        let value = value.strip_prefix(' ').unwrap_or(value);
        match &mut self.data {
            Some(data) => {
                data.push('\n');
                data.push_str(value);
            }
            None => self.data = Some(value.to_owned()),
        }
    }
}

/// [`route::ALIVE`]'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alive {
    /// `ok` while the process answers.
    pub status: String,
}

/// [`route::AUTH_STATUS`]'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthStatus {
    /// Whether an operator account exists.
    pub is_setup: bool,
    /// Whether sign-in is locked after too many wrong passwords.
    pub is_locked: bool,
    /// Whether the account has a PIN.
    pub has_pin: bool,
    /// Whether sign-in also needs an authenticator code.
    #[serde(default)]
    pub totp_enabled: bool,
    /// Whether the credential vault is open on this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_open: Option<bool>,
    /// Whether first-run setup was finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_finished: Option<bool>,
    /// Whether the vault was already secured when the account was made.
    #[serde(default)]
    pub vault_presecured: Option<bool>,
    /// Why start-up is paused, when it is.
    #[serde(default)]
    pub migration_blocked: Option<String>,
}

/// [`route::SIGN_IN`]'s answer. The session is a bearer credential: a
/// client keeps it in memory only, wipes it when done, and never writes it
/// to a file or a log. `Debug` leaves it out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedIn {
    /// The session, sent back as `Authorization: Bearer ...`.
    pub token: String,
    /// The account's name.
    #[serde(default)]
    pub username: Option<String>,
    /// When the session ends (RFC 3339): the next 08:00 IST.
    pub expires_at: String,
    /// The mode the session starts in; carrying on a setup leaves it out.
    #[serde(default)]
    pub mode: String,
}

impl std::fmt::Debug for SignedIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignedIn")
            .field("username", &self.username)
            .field("expires_at", &self.expires_at)
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

/// How a part of the engine is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
    /// Working.
    Ok,
    /// Working with a fault, or partly measured.
    Degraded,
    /// Not working.
    Error,
    /// Not measured or not reported.
    Unavailable,
    /// A status this client does not know.
    #[default]
    #[serde(other)]
    Unknown,
}

/// Whose figure a reading is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// The computer the engine runs on.
    Host,
    /// The engine's own process.
    Process,
    /// Example figures, never this computer's.
    Sample,
    /// Not measured.
    Unavailable,
    /// A scope this client does not know.
    #[serde(other)]
    Other,
}

/// [`route::HEALTH`]'s answer (a bare document, not an [`Answer`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Health {
    /// The roll-up of brokers, storage, disk and memory. The processor,
    /// graphics card and network never change it.
    pub status: Condition,
    /// When it was read, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<f64>,
    /// Which part of the engine read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vantage: Option<String>,
    /// The broker sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broker: Option<BrokerReading>,
    /// The DuckDB stores.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duckdb: Option<StoreReading>,
    /// The data folder's disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<DiskReading>,
    /// The host's memory, with the engine's own beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<MemoryReading>,
    /// The host's processor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<CpuReading>,
    /// The host's graphics card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<GpuReading>,
    /// The host's network counters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkReading>,
}

/// The broker sessions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrokerReading {
    /// How they are doing.
    pub status: Condition,
    /// Sessions signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected: Option<u32>,
    /// Sessions not signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disconnected: Option<u32>,
    /// Every session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u32>,
    /// Each account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accounts: Option<Vec<BrokerAccount>>,
    /// Why it is not reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Why the check failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// One broker account's session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrokerAccount {
    /// The account's id in FlintTrade.
    pub account_id: String,
    /// Whether it is signed in.
    pub connected: bool,
}

/// The DuckDB stores. The file list (with paths) is not read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreReading {
    /// How they are doing.
    pub status: Condition,
    /// Files checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<u32>,
    /// Files that opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readable: Option<u32>,
    /// Files that did not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreadable: Option<u32>,
    /// Why it is not reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The data folder's disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiskReading {
    /// How full it is.
    pub status: Condition,
    /// Whose figure it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    /// Size, GB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_gb: Option<f64>,
    /// Used, GB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_gb: Option<f64>,
    /// Free, GB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_gb: Option<f64>,
    /// Used, percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_pct: Option<f64>,
    /// Used, percent (the older name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent_used: Option<f64>,
    /// Why it is not measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Why the check failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// The host's memory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryReading {
    /// How full it is.
    pub status: Condition,
    /// Whose figure it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    /// Used, MB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_mb: Option<f64>,
    /// Size, MB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_mb: Option<f64>,
    /// Used, percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_pct: Option<f64>,
    /// The engine's own process.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<ProcessMemory>,
    /// Why it is not measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The engine's own memory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcessMemory {
    /// `process`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    /// Resident, MB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rss_mb: Option<f64>,
    /// Virtual, MB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vms_mb: Option<f64>,
    /// Share of the host's memory, percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<f64>,
}

/// The host's processor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CpuReading {
    /// How busy it is.
    pub status: Condition,
    /// Whose figure it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    /// Busy, percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_pct: Option<f64>,
    /// Logical cores.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cores: Option<u32>,
    /// Why it is not measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The host's graphics card, when one reports.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuReading {
    /// How full its memory is.
    pub status: Condition,
    /// Whose figure it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    /// Its name, or how many there are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// How many cards are summed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    /// Memory used, MB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_mb: Option<f64>,
    /// Memory, MB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_mb: Option<f64>,
    /// Busiest card, percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_pct: Option<f64>,
    /// Why it is not measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The host's network counters since it started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkReading {
    /// `ok` when read.
    pub status: Condition,
    /// Whose figure it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    /// Bytes sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes_sent: Option<u64>,
    /// Bytes received.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes_recv: Option<u64>,
    /// Why it is not measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// [`route::LATENCY`]'s data: each broker's order round trips since the
/// engine started, by the broker's name.
pub type Latency = BTreeMap<String, BrokerLatency>;

/// One broker's order round trips.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrokerLatency {
    /// Orders timed.
    pub count: u64,
    /// Mean, milliseconds.
    pub avg_ms: f64,
    /// Median, milliseconds.
    pub p50_ms: f64,
    /// 95th percentile, milliseconds.
    pub p95_ms: f64,
    /// 99th percentile, milliseconds.
    pub p99_ms: f64,
}

/// [`route::ACTION_LOG`]'s data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionLogPage {
    /// Newest first.
    pub entries: Vec<ActionEntry>,
    /// Entries in the log.
    pub total: u64,
    /// This page, from 1.
    pub page: u32,
    /// Entries a page.
    pub per_page: u32,
    /// Pages.
    pub pages: u32,
}

/// One action the operator or the engine took.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionEntry {
    /// The entry's id.
    pub log_id: String,
    /// When, as Flask writes a time: `Wed, 16 Dec 2026 05:00:08 GMT`.
    pub timestamp: String,
    /// A dotted code, such as `auth.login`.
    pub action: String,
    /// Who: the account's name, or `system`.
    pub user: String,
    /// Where from, when known.
    #[serde(default)]
    pub ip: Option<String>,
    /// What else was recorded, as the engine wrote it.
    #[serde(default)]
    pub details: serde_json::Value,
}

/// [`route::ORDER_AUDIT`]'s data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditDay {
    /// Newest first.
    pub logs: Vec<AuditEvent>,
    /// Events that day.
    pub total: u64,
}

/// One event of the order and safety audit, from its hash-chained log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditEvent {
    /// When, RFC 3339 in IST.
    pub timestamp: String,
    /// What happened, such as `ORDER_PLACED` or `SAFETY_CHECK`.
    pub event_type: String,
    /// The strategy, or `manual`.
    #[serde(default)]
    pub strategy: String,
    /// The symbol as the exchange writes it.
    #[serde(default)]
    pub symbol: String,
    /// The exchange segment.
    #[serde(default)]
    pub exchange: String,
    /// BUY or SELL, on an order.
    #[serde(default)]
    pub action: String,
    /// Units, on an order; 0 otherwise.
    #[serde(default)]
    pub quantity: f64,
    /// Price, on an order; 0 otherwise.
    #[serde(default, with = "flinttrade_core::journal::money::wire")]
    pub price: Decimal,
    /// The safety layer, on a check.
    #[serde(default)]
    pub layer: String,
    /// ALLOW or BLOCK, on a check.
    #[serde(default)]
    pub verdict: String,
    /// Why, when given.
    #[serde(default)]
    pub reason: String,
}

/// Whose fills the journal shows. Practice results are never shown among
/// real ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Traded {
    /// The Practice account's.
    Practice,
    /// Those made at the user's brokers, in FlintTrade or elsewhere.
    AtBrokers,
}

impl Traded {
    /// Both, in the order the journal offers them.
    pub const ALL: [Self; 2] = [Self::Practice, Self::AtBrokers];

    /// As the engine writes it.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Practice => "practice",
            Self::AtBrokers => "live",
        }
    }
}

/// [`route::JOURNAL_FILLS`]'s data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JournalPage {
    /// The fills, oldest first, cut to the limit asked for.
    pub trades: Vec<JournalFill>,
    /// How many fills the range holds before the cut.
    pub total: u64,
}

impl JournalPage {
    /// Whether every fill is of `kind`. An engine that does not know the
    /// brokers' trades answers with others.
    #[must_use]
    pub fn is_of(&self, kind: Traded) -> bool {
        self.trades.iter().all(|fill| match kind {
            Traded::Practice => fill.mode.as_deref() != Some("live"),
            Traded::AtBrokers => fill.mode.as_deref() == Some("live"),
        })
    }
}

/// One fill the engine journalled. Amounts are floats on the wire, read
/// exactly into decimals on arrival.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JournalFill {
    /// When it filled: ISO 8601, UTC with no offset, as the trade store
    /// keeps it.
    pub timestamp: String,
    /// The broker's order id.
    #[serde(default)]
    pub orderid: Option<String>,
    /// The symbol as the exchange writes it.
    pub symbol: String,
    /// The exchange segment.
    pub exchange: String,
    /// BUY or SELL.
    pub action: String,
    /// Units.
    pub quantity: i64,
    /// The fill price.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub price: Decimal,
    /// The product (MIS, NRML, CNC).
    #[serde(default)]
    pub product: Option<String>,
    /// The strategy, `manual`, or `Restored from backup`.
    #[serde(default)]
    pub strategy: Option<String>,
    /// The entry price, on a closing leg.
    #[serde(default, with = "flinttrade_core::journal::money::wire::option")]
    pub entry_price: Option<Decimal>,
    /// The exit price, on a closing leg.
    #[serde(default, with = "flinttrade_core::journal::money::wire::option")]
    pub exit_price: Option<Decimal>,
    /// The realised P&L, on a closing leg.
    #[serde(default, with = "flinttrade_core::journal::money::wire::option")]
    pub pnl: Option<Decimal>,
    /// Slippage, when measured.
    #[serde(default, with = "flinttrade_core::journal::money::wire::option")]
    pub slippage: Option<Decimal>,
    /// Charges.
    #[serde(default, with = "flinttrade_core::journal::money::wire::option")]
    pub fees: Option<Decimal>,
    /// `live` for a fill made at a broker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// The broker account of such a fill, as `broker:account`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

impl JournalFill {
    /// The fill as the review reads it.
    #[must_use]
    pub fn read(&self) -> flinttrade_core::journal::review::Fill {
        flinttrade_core::journal::review::Fill::read(
            &self.timestamp,
            self.orderid.as_deref(),
            &self.symbol,
            &self.exchange,
            &self.action,
            self.quantity,
            self.price,
            self.entry_price,
            self.exit_price,
            self.pnl,
            self.fees,
            self.strategy.as_deref(),
        )
    }
}

/// [`route::JOURNAL_NOTE`]'s data: one day's note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyNote {
    /// The IST day, `YYYY-MM-DD`.
    pub date: String,
    /// The note; empty when there is none.
    pub content: String,
    /// When it was last saved (RFC 3339); `None` when there is no note.
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// [`route::BROKER_CATALOGUE`]'s data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrokerCatalogue {
    /// One row a broker, in the engine's order.
    pub brokers: Vec<CatalogueBroker>,
}

/// One broker in the catalogue. Its login methods' input fields, the
/// The broker MCP setup notes are not read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogueBroker {
    /// FlintTrade's id for the broker: `dhan`, `kotakneo`.
    pub adapter_id: String,
    /// The broker's name: `Dhan`, `Kotak Neo`.
    pub display_name: String,
    /// Whether an account can be signed in to it today.
    #[serde(default)]
    pub connectable: bool,
    /// Whether the broker sends live API orders only from a fixed outbound
    /// address.
    #[serde(default)]
    pub requires_static_ip: bool,
    /// Whether people who use the broker have confirmed FlintTrade's orders
    /// there with real money. An engine that does not say has not heard so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tried_with_real_money: bool,
    /// What still keeps sign-in closed, in the engine's words.
    #[serde(default)]
    pub native_connect_blockers: Vec<String>,
    /// The exchanges the adapter knows: `NSE`, `NFO`.
    #[serde(default)]
    pub exchanges: Vec<String>,
    /// The ways to sign in.
    #[serde(default)]
    pub auth_methods: Vec<LoginMethod>,
    /// Where the broker's own page sends the person back to: the address to
    /// register with the app made at the broker.
    #[serde(default)]
    pub oauth_redirect_uri: Option<String>,
    /// The broker's own SDK package, when the adapter uses one.
    #[serde(default)]
    pub sdk_pin: Option<String>,
    /// Whether that SDK is installed at the pinned version.
    #[serde(default)]
    pub sdk_attestation: Option<SdkAttestation>,
}

/// One way to sign in to a broker, with the boxes its form has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginMethod {
    /// The method's id: `oauth`, `access_token`.
    pub id: String,
    /// Its name, in the engine's words.
    pub label: String,
    /// How it runs.
    pub kind: LoginKind,
    /// One line on how it works, in the engine's words.
    #[serde(default)]
    pub description: String,
    /// What it asks for, in the form's order.
    #[serde(default)]
    pub fields: Vec<LoginField>,
    /// Sent with what was typed, as they are.
    #[serde(default)]
    pub credential_defaults: std::collections::BTreeMap<String, String>,
}

/// One thing a login method asks for. The engine never sends a value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginField {
    /// The name it is sent by: `api_key`.
    pub name: String,
    /// What it is called, in the engine's words.
    pub label: String,
    /// Whether it is hidden as it is typed.
    #[serde(default = "yes")]
    pub secret: bool,
    /// Whether the sign-in needs it.
    #[serde(default = "yes")]
    pub required: bool,
    /// A line of help, or empty.
    #[serde(default)]
    pub help: String,
}

const fn yes() -> bool {
    true
}

/// How a login method runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginKind {
    /// The details are typed into FlintTrade.
    Direct,
    /// The broker's own page approves it, in the browser.
    Oauth,
    /// A kind this client does not know.
    #[serde(other)]
    Other,
}

/// Whether a broker's SDK is installed as pinned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SdkAttestation {
    /// The package.
    #[serde(default)]
    pub pin: Option<String>,
    /// The version FlintTrade pins.
    #[serde(default)]
    pub pinned_version: Option<String>,
    /// The version installed.
    #[serde(default)]
    pub installed_version: Option<String>,
    /// What the check found.
    pub status: SdkStatus,
}

/// What the SDK check found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SdkStatus {
    /// Installed at the pinned version.
    Ok,
    /// Installed at another version.
    Mismatch,
    /// Not installed.
    Missing,
    /// Not pinned yet.
    Skipped,
    /// The adapter talks to the broker's API directly.
    NotRequired,
    /// Not checked, or a status this client does not know.
    #[default]
    #[serde(other)]
    Unknown,
}

/// [`route::BROKER_PAGE`]'s data: the broker's own page to open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrokerPage {
    /// The page, at the broker.
    pub auth_url: String,
}

/// What came of a change to a broker account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountChanged {
    /// The change as the engine wrote it down.
    pub receipt: AccountReceipt,
    /// `session_present` when the account is signed in now.
    #[serde(rename = "runtimeStatus")]
    pub runtime_status: String,
}

/// A change to a broker account, as written down.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountReceipt {
    /// `committed` when it was made.
    pub state: String,
}

/// Why a change to a broker account was not made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRefusal {
    /// The stable code: `account_wrong_user`.
    #[serde(default)]
    pub error: Option<String>,
    /// Seconds to wait before asking again.
    #[serde(default)]
    pub retry_after: Option<u32>,
}

/// [`route::BROKER_ACCOUNTS`]'s data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VaultAccounts {
    /// The accounts, in the vault's order.
    pub accounts: Vec<VaultAccount>,
}

/// One broker account in the vault, and its session. No credential.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VaultAccount {
    /// The broker: `dhan`.
    pub adapter_id: String,
    /// The account's id at the broker (a client code). A client shows it
    /// masked.
    pub account_id: String,
    /// The name the operator gave it, if any.
    #[serde(default)]
    pub label: Option<String>,
    /// Whether it is the account orders would go to.
    #[serde(default)]
    pub is_primary: bool,
    /// Whether it is signed in now.
    #[serde(default)]
    pub has_session: Option<bool>,
    /// When the session ends, Unix seconds.
    #[serde(default)]
    pub expires_at: Option<serde_json::Number>,
    /// Whether the session reads only.
    #[serde(default)]
    pub read_only: Option<bool>,
    /// Whether a read (quotes, depth) through the session has worked.
    #[serde(default)]
    pub read_smoke_ok: Option<bool>,
    /// The last sign-in failed and needs a fresh one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_relogin: Option<bool>,
    /// The last sign-in could not reach the broker; trying later may work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_retryable: Option<bool>,
    /// The last sign-in's message, in the engine's words. Not shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_error: Option<String>,
    /// A sign-in held for the operator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<SignInOutcome>,
}

/// A sign-in that needs the operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignInOutcome {
    /// The broker refused it.
    Rejected,
    /// No answer came from the broker.
    Unconfirmed,
    /// An outcome this client does not know.
    #[serde(other)]
    Other,
}

/// [`route::ACCOUNT_STATUS`]'s data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountStatusPage {
    /// One row an account.
    pub accounts: Vec<AccountState>,
    /// The counts over them.
    pub summary: AccountSummary,
}

/// One account's sign-in state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountState {
    /// Where the account lives: `native`.
    #[serde(default)]
    pub source: Option<String>,
    /// The broker: `dhan`.
    pub broker: String,
    /// The broker's name.
    #[serde(default)]
    pub broker_display: Option<String>,
    /// The account's id at the broker. A client shows it masked.
    pub account_id: String,
    /// The account's label, or the broker's name and the full id. Not
    /// shown as it is, since it can hold the id.
    pub name: String,
    /// Whether sign-in to the broker is open.
    pub enabled: bool,
    /// Whether it is signed in now.
    pub connected: bool,
    /// Whether it is signed in today.
    pub authenticated: bool,
    /// Whether it needs a fresh sign-in.
    pub needs_reauth: bool,
    /// Whether the broker could not take a sign-in just now.
    #[serde(default)]
    pub login_retryable: bool,
    /// Always 0 today.
    #[serde(default)]
    pub latency_ms: Option<serde_json::Number>,
    /// Why it is not signed in, in the engine's words. Not shown.
    #[serde(default)]
    pub error: String,
    /// When the engine looked (RFC 3339).
    #[serde(default)]
    pub checked_at: Option<String>,
    /// When the session ends, Unix seconds.
    #[serde(default)]
    pub expires_at: Option<serde_json::Number>,
    /// Whether its session reads only and takes no order; missing when it
    /// is not signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
    /// Whether its broker takes an order with its stop-loss and target in
    /// one; missing when it is not signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exits_with_entry: Option<bool>,
    /// Whether orders through FlintTrade's connection to its broker were
    /// tried with real money; missing when it is not signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tried_with_real_money: Option<bool>,
}

/// The counts over the accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountSummary {
    /// Every account.
    pub total: u32,
    /// Signed in now.
    pub connected: u32,
    /// Signed in today.
    pub authenticated: u32,
    /// Needing a fresh sign-in.
    pub needs_reauth: u32,
}

/// [`route::RATE_LIMITS`]'s answer (a bare document, not an [`Answer`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RateLimits {
    /// `success`.
    pub status: String,
    /// By broker id. Empty when no broker is throttled.
    #[serde(default)]
    pub limits: BTreeMap<String, RateLimit>,
}

/// One broker's limits, in requests a second. A data or quote limit of 0
/// is no limit of FlintTrade's own; the broker's still apply.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RateLimit {
    /// Orders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<f64>,
    /// Data reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<f64>,
    /// Quote reads, where the broker counts them apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<f64>,
}

/// [`route::RECORDER`]'s data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Recorder {
    /// Whether the person has it on.
    pub enabled: bool,
    /// The room it may take.
    pub limit_bytes: u64,
    /// What it records, by FlintTrade's id, and in what detail.
    #[serde(default)]
    pub instruments: BTreeMap<String, String>,
    /// Where it stands.
    pub state: RecorderState,
    /// What stops or harms it now, by code.
    #[serde(default)]
    pub faults: Vec<String>,
    /// Prices written since the engine started.
    pub written: u64,
    /// Prices lost since then.
    pub dropped: u64,
    /// The room its days take; none while that can't be read.
    #[serde(default)]
    pub used_bytes: Option<u64>,
    /// The days kept, oldest first: `2026-12-29`.
    #[serde(default)]
    pub days: Vec<String>,
}

/// Where the price recorder stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecorderState {
    /// It keeps every price that arrives.
    Recording,
    /// No live prices arrive.
    Waiting,
    /// A fault stops it.
    Paused,
    /// Turned off.
    Off,
}

/// [`route::TICK_STATUS`]'s data. The three flags are false while the
/// engine has no native price source to record from; the counters are the
/// recorder's own, kept while it runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TickStatus {
    /// Whether capture is turned on.
    pub enabled: bool,
    /// Whether the recorder runs.
    pub running: bool,
    /// Whether it is connected to its source.
    pub connected: bool,
    /// Ticks received.
    pub tick_count: u64,
    /// Ticks written to the store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persisted_tick_count: Option<u64>,
    /// Ticks waiting to be written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_tick_count: Option<u64>,
    /// Ticks dropped before they were written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_tick_count: Option<u64>,
    /// Ticks refused for a timestamp older than the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_source_timestamp_rejections: Option<u64>,
    /// Ticks refused for a timestamp in the future.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub future_source_timestamp_rejections: Option<u64>,
    /// Ticks refused for a timestamp that could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invalid_source_timestamp_rejections: Option<u64>,
    /// The symbols captured, by kind of feed (`ltp`, `quote`, `depth`).
    #[serde(default)]
    pub watchlist: BTreeMap<String, Vec<TickInstrument>>,
    /// Why capture is off, in the engine's words. Not shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// Every fault together, in the engine's words. Not shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// The feed connection's fault. Not shown; its presence is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport_error: Option<String>,
    /// Writing to the store failed. Not shown; its presence is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persistence_error: Option<String>,
    /// Ticks arrived with timestamps that could not be used. Not shown;
    /// its presence is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_timestamp_error: Option<String>,
    /// The engine could not set capture up. Not shown; its presence is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration_error: Option<String>,
}

/// One captured symbol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TickInstrument {
    /// `NSE`, `NFO`.
    pub exchange: String,
    /// `NIFTY`.
    pub symbol: String,
}

/// [`route::STORE_SUMMARY`]'s data: one entry a table of the local price
/// store, by table name (`ohlcv_1d`, `ohlcv_5m`). A table not made yet
/// reads as empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreSummary {
    /// By table name.
    pub tables: BTreeMap<String, StoreTable>,
}

/// One table of the local price store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreTable {
    /// Bars kept.
    pub rows: u64,
    /// Symbols with a bar.
    pub symbols: u64,
    /// The first bar's time, as the store writes it (`2026-12-14
    /// 00:00:00`); `None` when the table is empty.
    pub first: Option<String>,
    /// The last bar's time.
    pub last: Option<String>,
}

/// [`route::DATASETS`]'s data. The scope (the session's principal and
/// environment) is not read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatasetCatalogue {
    /// Recorded histories first, then the native feeds.
    pub datasets: Vec<Dataset>,
    /// What the local price store's bars count as: `unqualified_legacy`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_history: Option<String>,
}

/// One dataset in the catalogue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dataset {
    /// `history:<snapshot>` or `native:quote`.
    pub dataset_id: String,
    /// Where it comes from.
    pub source_kind: SourceKind,
    /// Whether it can be read.
    pub status: DatasetStatus,
    /// A recorded history's content hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
    /// What a recorded history is of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<DatasetIdentity>,
    /// How much of its sessions a recorded history holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<Coverage>,
    /// Why a native feed cannot be read: a code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Where a dataset comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    /// Bars recorded into the store, with a manifest.
    RecordedHistory,
    /// A feed of FlintTrade's own, not open yet.
    Native,
    /// A kind this client does not know.
    #[serde(other)]
    Other,
}

/// Whether a dataset can be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatasetStatus {
    /// Every bar its sessions call for.
    Available,
    /// Some bars missing.
    Partial,
    /// Nothing to read.
    Unavailable,
    /// A status this client does not know.
    #[serde(other)]
    Other,
}

/// What a recorded history is of. Its units, calendar and adjustment are
/// not read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatasetIdentity {
    /// The instrument: `NIFTY26DECFUT`.
    pub instrument_id: String,
    /// The exchange segment: `NFO`.
    pub venue: String,
    /// `future`, `equity`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_class: Option<String>,
    /// The bar length, in seconds.
    pub interval_seconds: u64,
}

/// How many bars a recorded history's sessions call for, and how many it
/// holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coverage {
    /// Bars its sessions call for.
    pub expected: u64,
    /// Bars it holds.
    pub observed: u64,
    /// The bars it lacks, by time (RFC 3339).
    #[serde(default)]
    pub missing: Vec<String>,
}

/// [`route::STRATEGY_FILES`]'s data.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrategyFiles {
    /// The one saved last first.
    pub strategies: Vec<SavedStrategy>,
}

/// A saved strategy, as the list gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedStrategy {
    /// Its number.
    pub id: i64,
    /// Its name in the latest version.
    pub name: String,
    /// The latest version, from 1.
    pub latest: i64,
    /// The short name of the platform it was imported from; none when it was
    /// made here.
    #[serde(default)]
    pub platform: Option<String>,
    /// When it was first saved.
    pub created_ms: i64,
    /// When the latest version was saved.
    pub updated_ms: i64,
}

/// What the versions of a saved strategy are read as.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrategyVersions {
    /// The newest first.
    pub versions: Vec<StrategyVersion>,
}

/// One version of a saved strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrategyVersion {
    /// Its number, from 1.
    pub number: i64,
    /// When it was saved.
    pub saved_ms: i64,
}

/// What saving a strategy answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrategySaved {
    /// Its number.
    pub id: i64,
    /// The version saved.
    pub version: i64,
}

/// A test of a strategy, as [`route::strategy_test`] gives it. `R` is what a
/// test of its kind finds.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(bound(deserialize = "R: Deserialize<'de>"))]
pub struct StrategyTest<R = TestResult> {
    /// Its number.
    pub id: u64,
    /// Where it is.
    pub state: TestState,
    /// How much of this stage is done, where that is known.
    #[serde(default)]
    pub done: Option<u64>,
    /// Of how much.
    #[serde(default)]
    pub of: Option<u64>,
    /// What it found, once done.
    #[serde(default)]
    pub result: Option<Box<R>>,
    /// Why it failed: a stable code.
    #[serde(default)]
    pub error: Option<String>,
    /// More about that, in words.
    #[serde(default)]
    pub message: Option<String>,
}

/// Where a test is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestState {
    /// Reading or downloading prices.
    Prices,
    /// It runs.
    Running,
    /// It has a result.
    Done,
    /// It was stopped.
    Stopped,
    /// It failed.
    Failed,
}

/// What a test found.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TestResult {
    /// How many candles it ran on.
    pub candles: u64,
    /// When the first opened.
    #[serde(default)]
    pub first: Option<flinttrade_core::ist::IstDateTime>,
    /// When the last did.
    #[serde(default)]
    pub last: Option<flinttrade_core::ist::IstDateTime>,
    /// The closed trades, oldest first, with no charges and no slippage.
    pub trades: Vec<TestTrade>,
    /// Units still held at the end, below zero when sold.
    pub open_units: Decimal,
    /// How often an order was refused, by why.
    #[serde(default)]
    pub refused: std::collections::BTreeMap<String, u64>,
    /// How often an entry was skipped, by why.
    #[serde(default)]
    pub skipped: std::collections::BTreeMap<String, u64>,
    /// How they compare with the list given.
    #[serde(default)]
    pub comparison: Option<TestComparison>,
    /// What is known about the prices it ran on.
    #[serde(default)]
    pub prices: TestPrices,
    /// How a script ended; none for a strategy.
    #[serde(default)]
    pub ended: Option<ScriptEnd>,
    /// What a script's result depends on.
    #[serde(default)]
    pub notes: Vec<String>,
    /// What a script printed.
    #[serde(default)]
    pub printed: String,
    /// What a script said went wrong.
    #[serde(default)]
    pub errors: String,
}

/// What is known about a test's prices.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct TestPrices {
    /// Moves that were nobody's profit or loss, for a share.
    #[serde(default)]
    pub breaks: Option<TestBreaks>,
    /// How many trades were opened or closed in a candle in which nothing
    /// was traded.
    #[serde(default)]
    pub without_trading: u64,
}

/// Large moves over a night the test held the share through.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct TestBreaks {
    /// Those with a cause in NSE's files, such as a demerger.
    #[serde(default)]
    pub found: Vec<TestBreak>,
    /// The days whose file could not be read, `2026-12-14`.
    #[serde(default)]
    pub not_checked: Vec<String>,
}

/// One of them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TestBreak {
    /// The day, `2026-12-11`.
    pub day: String,
    /// Why, in NSE's words.
    #[serde(default)]
    pub causes: Vec<String>,
}

/// One closed trade. Its times are when its candles opened.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TestTrade {
    /// What was traded, when a script traded several.
    #[serde(default)]
    pub symbol: Option<String>,
    /// `buy` for long, `sell` for short.
    pub side: TestSide,
    /// Units.
    pub units: Decimal,
    /// When it was entered.
    pub entry_time: flinttrade_core::ist::IstDateTime,
    /// At what price.
    pub entry_price: Decimal,
    /// When it was closed.
    pub exit_time: flinttrade_core::ist::IstDateTime,
    /// At what price.
    pub exit_price: Decimal,
    /// What closed it: `close`, `reverse`, `stop`, `target` or `trail`.
    #[serde(default)]
    pub exit_reason: Option<String>,
    /// Nothing was traded in the candle it was opened or closed in.
    #[serde(default)]
    pub without_trading: bool,
}

/// Which way a trade went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TestSide {
    /// Bought first.
    Buy,
    /// Sold first.
    Sell,
}

/// How a test's trades compare with another platform's.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TestComparison {
    /// The verdict.
    pub label: TestLabel,
    /// Trades that are the same.
    pub same: u64,
    /// The other platform's trades that were compared.
    pub theirs: u64,
    /// Ours.
    pub ours: u64,
    /// The other platform's outside the days tested, not compared.
    pub outside: u64,
    /// The other platform's still open when its list was made.
    #[serde(default)]
    pub still_open: u64,
    /// Every trade that differs.
    pub differences: Vec<TestDifference>,
    /// The likely reason, in a sentence.
    #[serde(default)]
    pub reason: Option<String>,
}

/// A comparison's verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestLabel {
    /// Every trade is the same.
    Matches,
    /// At least nine in ten are.
    MatchesExcept,
    /// Fewer are.
    DoesNotMatch,
    /// There was nothing to compare.
    NotCompared,
}

/// A trade that differs.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TestDifference {
    /// What differs: `only_theirs`, `only_ours`, `entry_time`,
    /// `entry_price`, `exit_time`, `exit_price` or `units`.
    pub kind: String,
    /// The other platform's trade.
    #[serde(default)]
    pub theirs: Option<TestTrade>,
    /// Ours.
    #[serde(default)]
    pub ours: Option<TestTrade>,
}

/// How a script's test ended.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptEnd {
    /// At the last candle, or by itself.
    Finished,
    /// It asked for something a test can't give.
    NotPossible(String),
    /// The script failed.
    Failed,
    /// It worked too long on one candle.
    TooSlow,
    /// It was stopped, and why.
    Stopped(String),
}

/// The download that testing a script needs
/// ([`route::STRATEGY_TESTS_PYTHON`]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ScriptDownload {
    /// Whether it is there.
    pub state: DownloadState,
    /// Its size.
    pub bytes: u64,
    /// How much has arrived.
    #[serde(default)]
    pub done: u64,
    /// Why the last try failed: a stable code.
    #[serde(default)]
    pub error: Option<String>,
}

/// Where the download is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadState {
    /// Not there.
    Absent,
    /// On its way.
    Downloading,
    /// There.
    Installed,
}

/// Why a test was not started: a stable code, and words where the code does
/// not say it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct TestRefusal {
    /// The code.
    pub error: String,
    /// The words.
    #[serde(default)]
    pub message: Option<String>,
    /// A strategy's mistakes.
    #[serde(default)]
    pub problems: Vec<TestProblem>,
    /// What to know before a strategy is started, when the code is
    /// `start_warnings`.
    #[serde(default)]
    pub warnings: Vec<StartWarning>,
}

/// One thing to know before a strategy is started.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StartWarning {
    /// A stable code; a start that names it has read it.
    pub code: String,
    /// What is held already, for `position_held`.
    #[serde(default)]
    pub side: Option<TestSide>,
    /// How much of it.
    #[serde(default)]
    pub units: Option<Decimal>,
}

/// One mistake in a strategy.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TestProblem {
    /// What is wrong.
    pub message: String,
}

/// [`route::STRATEGY_RUNS`]'s data.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct StrategyRuns {
    /// The newest first, without their orders.
    pub runs: Vec<StrategyRun>,
}

/// A saved strategy at work on the Practice account, or one that was.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StrategyRun {
    /// Its number, until the engine ends.
    pub id: u64,
    /// The saved strategy's number.
    pub strategy: i64,
    /// Its name.
    pub name: String,
    /// The exchange's code of what it trades: `NSE`.
    pub exchange: String,
    /// The code of it: `ITC`, `NIFTY29DEC26FUT`.
    pub symbol: String,
    /// `MIS`, `CNC` or `NRML`.
    pub product: String,
    /// When it was started.
    pub started: flinttrade_core::ist::IstDateTime,
    /// Where it is.
    pub state: AtWork,
    /// Why it is over: a stable code.
    #[serde(default)]
    pub reason: Option<String>,
    /// More about that, in words.
    #[serde(default)]
    pub message: Option<String>,
    /// Why its last candles or prices could not be had: a stable code.
    #[serde(default)]
    pub problem: Option<String>,
    /// What it holds.
    #[serde(default)]
    pub position: Option<RunPosition>,
    /// The options it holds, for one that chooses them itself.
    #[serde(default)]
    pub legs: Option<Vec<RunLeg>>,
    /// Its entries that wait for their price.
    #[serde(default)]
    pub waiting_entries: u64,
    /// When the last candle it saw opened.
    #[serde(default)]
    pub last_candle: Option<flinttrade_core::ist::IstDateTime>,
    /// The live price, when there is one.
    #[serde(default)]
    pub price: Option<Decimal>,
    /// What it made or lost since its start, in rupees.
    #[serde(default)]
    pub profit: Option<Decimal>,
    /// The last thing it did, or could not do.
    #[serde(default)]
    pub last_order: Option<RunOrder>,
    /// What it did, the newest first; none in the list of runs.
    #[serde(default)]
    pub orders: Vec<RunOrder>,
}

/// Where a strategy at work is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AtWork {
    /// The candles before its start are being read.
    Preparing,
    /// It works.
    Running,
    /// The user or the kill switch ended it.
    Stopped,
    /// It could not go on.
    Failed,
}

/// What a strategy at work holds.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RunPosition {
    /// `buy` for long, `sell` for short.
    pub side: TestSide,
    /// Units.
    pub units: Decimal,
    /// At what price, on average.
    pub average_price: Decimal,
}

/// An option a strategy at work holds.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RunLeg {
    /// The option's code: `NIFTY29DEC2626000CE`.
    pub symbol: String,
    /// Its side, units and average price.
    #[serde(flatten)]
    pub held: RunPosition,
}

/// One thing a strategy at work did, or did not do.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RunOrder {
    /// When.
    pub at: flinttrade_core::ist::IstDateTime,
    /// `filled`, `refused`, `skipped`, `not_done` or `closed_elsewhere`.
    pub state: String,
    /// The option it was in, for a strategy that chooses them itself.
    #[serde(default)]
    pub symbol: Option<String>,
    /// Bought or sold, once filled.
    #[serde(default)]
    pub side: Option<TestSide>,
    /// Units.
    #[serde(default)]
    pub units: Option<Decimal>,
    /// At what price.
    #[serde(default)]
    pub price: Option<Decimal>,
    /// What set a filled order off: `entry`, `close`, `stop` and so on.
    #[serde(default)]
    pub reason: Option<String>,
    /// Why it was not done: a stable code.
    #[serde(default)]
    pub code: Option<String>,
    /// The same in the engine's words.
    #[serde(default)]
    pub message: Option<String>,
}

/// [`route::OVERNIGHT`]'s data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Overnight {
    /// What the user chose.
    pub settings: OvernightSettings,
    /// What the run is doing.
    pub state: OvernightState,
    /// It ends after the test under way.
    pub stopping: bool,
    /// The newest report, which grows while a run goes on.
    #[serde(default)]
    pub latest: Option<OvernightReport>,
}

/// What the overnight run is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OvernightState {
    /// It waits for the night, or is off.
    Waiting,
    /// Past prices are read.
    Prices,
    /// It tests.
    Testing,
}

/// What the overnight run tests, and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OvernightSettings {
    /// Whether it runs.
    pub on: bool,
    /// When it starts in India: `18:00`.
    pub start: String,
    /// The shares and funds, by FlintTrade's id.
    pub shares: Vec<String>,
    /// The saved strategies, by number.
    pub strategies: Vec<i64>,
    /// Whether the price range forecast is tested too.
    pub forecaster: bool,
    /// The broker whose published price the trades pay.
    pub broker: Option<String>,
    /// Rupees for each share.
    pub money: Decimal,
    /// How much of a share's price is the user's own, in percent, when it is
    /// kept overnight; the broker lends the rest.
    #[serde(default = "in_full")]
    pub own_percent: u8,
}

const fn in_full() -> u8 {
    100
}

/// What [`route::OVERNIGHT_REPORTS`] is read as.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OvernightReports {
    /// The newest first.
    pub reports: Vec<OvernightReport>,
}

/// What one night found.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OvernightReport {
    /// When it began.
    pub began: flinttrade_core::ist::IstDateTime,
    /// Whether it got to its end.
    pub finished: bool,
    /// The first day no test was given: `2026-04-01`.
    pub sealed_from: String,
    /// The user's names of the ideas that are their strategies.
    #[serde(default)]
    pub names: BTreeMap<String, String>,
    /// What was tested.
    pub tested: Vec<OvernightTested>,
    /// What was not, and why, by code.
    pub left: Vec<(String, String)>,
}

/// One idea that was tested.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OvernightTested {
    /// The idea.
    pub idea: String,
    /// The versions tried.
    pub versions: Vec<String>,
    /// How it ended.
    pub ending: OvernightEnding,
}

/// How the test of an idea ended.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OvernightEnding {
    /// It passed every check. It is not in use: that is the user's choice.
    Ready(OvernightFinding),
    /// It did not pass them all.
    Failed(OvernightFinding),
    /// It could not be tested, for this reason.
    Broken(String),
}

/// What a test found.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OvernightFinding {
    /// The version picked for the latest days.
    pub version: String,
    /// Each check in words, and whether it passed.
    pub checks: Vec<(String, bool)>,
}

/// [`route::STRATEGIES`]'s data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrategyList {
    /// By id.
    pub strategies: Vec<UploadedStrategy>,
}

/// A strategy the operator uploaded, and how its process is doing. The
/// process id and the log's path are not read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UploadedStrategy {
    /// The runner's id for it, used to read its log.
    pub strategy_id: String,
    /// The name it was uploaded with.
    pub name: String,
    /// Its process.
    pub state: ProcessState,
    /// Why it is in that state: `idle`, `running`, `exit_nonzero` and the
    /// like.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Memory its process tree uses, in MB, while it runs.
    #[serde(default)]
    pub memory_mb: Option<f64>,
    /// How long it has run, in seconds.
    #[serde(default)]
    pub uptime_seconds: Option<f64>,
    /// How its process ended, when it crashed or stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    /// Whether its first process ended while others it started still run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leader_exited: Option<bool>,
    /// Whether the runner still answers for a process tree it could not
    /// read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ownership_retained: Option<bool>,
    /// The strategy's own lifecycle, when the runner holds one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle: Option<Lifecycle>,
}

/// An uploaded strategy's process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessState {
    /// Not running.
    Stopped,
    /// Running.
    Running,
    /// Ended on its own with a fault.
    Crashed,
    /// The runner could not read its process tree.
    #[serde(rename = "unknown")]
    Unreadable,
    /// A state this client does not know.
    #[serde(other)]
    Other,
}

/// A strategy's lifecycle, as the engine's strategy base class keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Lifecycle {
    /// Taking ticks.
    Active,
    /// Held: takes no ticks until resumed.
    Paused,
    /// Stopped.
    Stopped,
    /// Stopped by a fault.
    Error,
    /// A state this client does not know.
    #[serde(other)]
    Other,
}

/// [`route::strategy_log`]'s data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrategyLog {
    /// Whose log.
    pub strategy_id: String,
    /// Oldest first, as the strategy wrote them.
    pub lines: Vec<String>,
}

/// [`route::STRATEGY_RUNNERS`]'s data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunnerList {
    /// In the scheduler's order.
    pub strategies: Vec<StrategyRunner>,
}

/// A strategy registered with the engine's in-process scheduler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrategyRunner {
    /// Its name.
    pub name: String,
    /// Its lifecycle.
    pub state: Lifecycle,
    /// Whether its runner is going.
    pub is_running: bool,
    /// The exchange segment it trades.
    #[serde(default)]
    pub exchange: String,
    /// Ticks it has processed.
    #[serde(default)]
    pub tick_count: u64,
    /// Whether the scheduler set it aside after a fault it could not clean
    /// up.
    #[serde(default)]
    pub quarantined: bool,
    /// Why it is in that state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Its lifecycle again, as the process supervisor reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle: Option<Lifecycle>,
    /// `running`, `stopped`, `unknown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_state: Option<String>,
    /// Whether the scheduler still answers for a process it could not
    /// read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ownership_retained: Option<bool>,
}

/// [`route::SCHEDULED_JOBS`]'s data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobList {
    /// In the order they were registered. Empty when the engine runs no
    /// scheduler.
    pub jobs: Vec<ScheduledJob>,
}

/// A scheduled job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledJob {
    /// Its name: `post_market_analysis`.
    pub name: String,
    /// What it does and when, as it was registered.
    #[serde(default)]
    pub description: String,
    /// `cron` (at set times), `interval` or `date` (once).
    #[serde(default)]
    pub trigger_type: String,
    /// Whether it runs.
    pub status: JobStatus,
    /// When it last ran, RFC 3339 in IST; empty when it never ran.
    #[serde(default)]
    pub last_run: String,
    /// Times it ran.
    #[serde(default)]
    pub run_count: u64,
    /// Times it failed.
    #[serde(default)]
    pub error_count: u64,
    /// Why its last run failed, where the engine says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// Whether a scheduled job runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum JobStatus {
    /// Runs on its schedule.
    Active,
    /// Held until resumed.
    Paused,
    /// Switched off.
    Disabled,
    /// A status this client does not know.
    #[serde(other)]
    Other,
}

/// [`route::SCAN_ALERTS`]'s data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScanAlertList {
    /// Oldest first.
    pub alerts: Vec<ScanAlert>,
}

/// A saved scan that notifies on new matches.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScanAlert {
    /// Its id in the store.
    pub id: i64,
    /// Its name.
    pub name: String,
    /// Whether it runs.
    pub enabled: bool,
    /// Every condition must hold.
    #[serde(default)]
    pub conditions: Vec<ScanCondition>,
    /// `nifty50`, `niftybank`, `nifty200`, `all_fno` or `custom`.
    #[serde(default)]
    pub universe: String,
    /// The symbols, for a `custom` universe.
    #[serde(default)]
    pub symbols: Vec<String>,
    /// The exchange segment.
    #[serde(default)]
    pub exchange: String,
    /// The bar length: `1D`, `15m`.
    #[serde(default)]
    pub timeframe: String,
    /// How often it runs, in minutes.
    #[serde(default)]
    pub every_minutes: u32,
    /// How long a symbol stays quiet after it notified, in minutes.
    #[serde(default)]
    pub cooldown_minutes: u32,
    /// When it last ran, Unix milliseconds; `null` when it never ran.
    #[serde(default)]
    pub last_run_ms: Option<i64>,
    /// When it was made, Unix milliseconds.
    #[serde(default)]
    pub created_ms: i64,
    /// When it last changed, Unix milliseconds.
    #[serde(default)]
    pub updated_ms: i64,
    /// What its last run could not read, where the engine says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The shares its last run read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<u64>,
    /// Those that matched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched: Option<u64>,
}

/// [`route::SCHEDULES`]'s data.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScheduleList {
    /// Oldest first.
    pub schedules: Vec<StrategySchedule>,
}

/// A saved strategy that starts on the Practice account at a time of day and
/// stops at another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrategySchedule {
    /// Its number.
    pub id: u64,
    /// Whether it starts.
    pub enabled: bool,
    /// The saved strategy.
    pub strategy: i64,
    /// That strategy's name; none once it was deleted.
    #[serde(default)]
    pub name: Option<String>,
    /// The exchange segment.
    pub exchange: String,
    /// What it trades.
    pub symbol: String,
    /// How it holds it; as the strategy says when none.
    #[serde(default)]
    pub product: Option<String>,
    /// The strategy's settings that differ from its own.
    #[serde(default)]
    pub settings: BTreeMap<String, serde_json::Value>,
    /// The money it works with.
    #[serde(default)]
    pub money: Option<Decimal>,
    /// The warnings accepted beforehand, by code.
    #[serde(default)]
    pub understood: Vec<String>,
    /// `09:20`.
    pub start: String,
    /// `15:15`.
    pub stop: String,
    /// What it holds is closed as it stops.
    #[serde(default)]
    pub close: bool,
    /// `mon` to `sun`.
    pub days: Vec<String>,
    /// When it was made, changed or switched on, RFC 3339 in IST. It makes
    /// no start that was due before.
    #[serde(default)]
    pub since: String,
    /// What became of its last start.
    #[serde(default)]
    pub last: Option<ScheduleLast>,
    /// Why a start that is still tried was not made yet, by code.
    #[serde(default)]
    pub waits_for: Option<String>,
}

/// What became of a schedule's last start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleLast {
    /// The day it was for, `2026-12-31`.
    pub day: String,
    /// When that was settled, RFC 3339 in IST.
    pub at: String,
    /// Whether it started.
    pub started: bool,
    /// Why not, or how it ended, by code.
    #[serde(default)]
    pub reason: Option<String>,
    /// It is over; the strategy runs when it is not.
    pub over: bool,
}

/// [`route::day_report`]'s data: how a day went.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DayReport {
    /// The day, `2026-12-31`.
    pub day: String,
    /// Each side that traded: Practice, and the brokers. Never added
    /// together.
    pub sides: Vec<DaySide>,
}

/// One side's day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaySide {
    /// `practice` or `live`.
    pub account: String,
    /// Every order that filled.
    pub fills: u64,
    /// Those that closed something.
    pub trades: u64,
    /// Closed with a gain.
    pub won: u64,
    /// Closed with a loss.
    pub lost: u64,
    /// Fills that closed something, or may have, with a result that can't be
    /// worked out.
    #[serde(default)]
    pub unclear: u64,
    /// Made or lost before charges; none when one result is not known.
    #[serde(default)]
    pub gross_pnl: Option<f64>,
    /// What was charged, estimated; none when one is not known.
    #[serde(default)]
    pub charges: Option<f64>,
    /// What is left after charges.
    #[serde(default)]
    pub net_pnl: Option<f64>,
    /// The best trade.
    #[serde(default)]
    pub best: Option<DayTrade>,
    /// The worst one.
    #[serde(default)]
    pub worst: Option<DayTrade>,
    /// By strategy in Practice, by account at the brokers.
    #[serde(default)]
    pub parts: Vec<DayPart>,
}

/// One trade of a day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DayTrade {
    /// What was traded.
    pub symbol: String,
    /// What it made or lost, before charges.
    pub pnl: f64,
}

/// One strategy's, or one account's, part of a day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DayPart {
    /// Its name.
    pub name: String,
    /// The trades it closed.
    pub trades: u64,
    /// Those with a gain.
    pub won: u64,
    /// What they made or lost, before charges.
    pub pnl: f64,
}

/// [`route::AUTOMATION_NOTICES`]'s data.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationNotices {
    /// The newest first.
    pub notices: Vec<AutomationNotice>,
}

/// Something automation told the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationNotice {
    /// Its number, never used again.
    pub id: u64,
    /// When, RFC 3339 in IST.
    pub at: String,
    /// It tells of something that went wrong or needs the user.
    pub warning: bool,
    /// The heading.
    pub title: String,
    /// The words.
    pub body: String,
}

/// One condition of a scan alert.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScanCondition {
    /// What it measures: `rsi`, `volume_spike`.
    pub indicator: String,
    /// How it compares: `above`, `between`.
    pub operator: String,
    /// The level, or the low and high for `between`.
    pub value: ScanLevel,
    /// The indicator's settings, such as its period.
    #[serde(default)]
    pub params: BTreeMap<String, serde_json::Value>,
}

/// A scan condition's level.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ScanLevel {
    /// One level.
    One(f64),
    /// A low and a high.
    Range([f64; 2]),
}

/// One section of [`OperatorStatus`]: `{"status": "ok", "value": ...}`, or
/// `{"status": "unknown", "reason": ...}` when the engine could not read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusSection<T> {
    /// `ok`, or `unknown`.
    pub status: String,
    /// The value, when `ok`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<T>,
    /// Why it is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl<T> StatusSection<T> {
    /// The value, only when the section says `ok`.
    #[must_use]
    pub fn known(&self) -> Option<&T> {
        if self.status == "ok" {
            self.value.as_ref()
        } else {
            None
        }
    }
}

/// [`OperatorStatus`]'s kill switch: `{"status": "ok", "active": ...,
/// "reason": ...}`, or unknown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KillSwitchSection {
    /// `ok`, or `unknown`.
    pub status: String,
    /// Whether the engine's kill switch is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    /// Why it was turned on, or why the section is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// [`route::OPERATOR_STATUS`]'s data, the parts a client reads. The broker,
/// dispatch, decision-model, session and strategy sections are not read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperatorStatus {
    /// The session's signed mode claim: `practice` or `live`. Any other
    /// claim, the old engine's `explore` included, is read as unknown.
    pub mode: StatusSection<String>,
    /// Whether the session's claim unlocks Live.
    pub live_unlocked: StatusSection<bool>,
    /// The engine's own kill switch.
    pub kill_switch: KillSwitchSection,
    /// This computer's clock; `None` from an engine that doesn't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<ClockSection>,
    /// Whether the risk notice was accepted as it reads now; `None` from an
    /// engine that doesn't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk_notice: Option<StatusSection<bool>>,
}

/// [`OperatorStatus`]'s clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockSection {
    /// `ok`, or `unknown` when it was not compared.
    pub status: String,
    /// How far off it is, in words, once that is worth telling.
    #[serde(default)]
    pub gap: Option<String>,
    /// Whether new Live orders wait for it.
    #[serde(default)]
    pub holds: bool,
}

/// [`route::DECISION_STUDIO`]'s data. The key is never in it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DecisionLink {
    /// Whether a Studio is connected for AI's orders.
    pub connected: bool,
    /// The model asked, by its exact name.
    #[serde(default)]
    pub model: Option<String>,
    /// How the model stands, `ready` or why not; `None` with no Studio.
    #[serde(default)]
    pub state: Option<String>,
    /// How its files on this computer stand: `unchecked`, `checking`,
    /// `pinned`, or why they are not the ones FlintTrade expects.
    #[serde(default)]
    pub files: Option<String>,
}

impl DecisionLink {
    /// Whether the model answers AI's orders now.
    #[must_use]
    pub fn ready(&self) -> bool {
        self.connected && self.state.as_deref() == Some("ready")
    }
}

/// [`route::PRACTICE_FUNDS`]'s data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PracticeFundsAnswer {
    /// The Practice account's funds.
    pub funds: PracticeFunds,
}

/// The Practice account's funds, in rupees. Floats on the wire, read
/// exactly into decimals on arrival.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PracticeFunds {
    /// The capital the account started with.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub starting_capital: Decimal,
    /// Margin blocked by open positions and pending orders.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub used_margin: Decimal,
    /// Realised P&L since the account was last reset.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub realized_pnl: Decimal,
    /// Capital left after blocked margin.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub available_balance: Decimal,
    /// The ledger: starting capital plus realised P&L.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub current_balance: Decimal,
    /// The ledger with open option premium and equity applied.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub ledger_balance: Decimal,
    /// Whether futures MTM is settled into the ledger (never, in Practice).
    pub futures_mtm_in_ledger: bool,
    /// Charges estimated on the Practice fills.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub estimated_charges: Decimal,
    /// The ledger with open P&L added.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub total_equity: Decimal,
}

/// [`route::PRACTICE_POSITIONS`]'s data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PracticePositions {
    /// The open positions, most recently changed first.
    pub positions: Vec<PracticePosition>,
}

/// One open Practice position. The engine's spellings `realized_pnl` and
/// `unrealized_pnl`, kept for older readers, are not read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PracticePosition {
    /// The symbol as the exchange writes it.
    pub symbol: String,
    /// The exchange segment.
    pub exchange: String,
    /// The product: MIS, NRML, CNC.
    pub product: String,
    /// Units held: positive long, negative short.
    pub net_qty: i64,
    /// The average price of the open units.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub avg_price: Decimal,
    /// P&L booked on this contract.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub realised_pnl: Decimal,
    /// P&L on the open units at the last mark.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub unrealised_pnl: Decimal,
    /// When it last changed (RFC 3339, UTC).
    pub updated_at: String,
    /// Whether it came back from a Practice backup.
    #[serde(default)]
    pub restored: bool,
    /// The option's or future's expiry day, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expiry_date: Option<String>,
    /// Whether that expiry has passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expired: Option<bool>,
    /// The margin each contract blocks, of a crypto future.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit_margin: Option<Decimal>,
}

/// [`route::PRACTICE_ORDERS`]'s data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PracticeOrders {
    /// Today's orders (IST), newest first.
    pub orders: Vec<PracticeOrder>,
}

/// One Practice order. Its id is the sandbox's own and is not shown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PracticeOrder {
    /// The order's id. Empty when the engine names none.
    #[serde(default)]
    pub order_id: String,
    /// The symbol as the exchange writes it.
    pub symbol: String,
    /// The exchange segment.
    pub exchange: String,
    /// BUY or SELL.
    pub action: String,
    /// Units ordered.
    pub quantity: i64,
    /// The limit price; 0 for a market order.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub price: Decimal,
    /// What sets off a stop; 0 for any other order.
    #[serde(default, with = "flinttrade_core::journal::money::wire")]
    pub trigger_price: Decimal,
    /// MARKET, LIMIT, SL or SL-M.
    pub order_type: String,
    /// The product.
    pub product: String,
    /// PENDING, COMPLETE, CANCELLED or REJECTED.
    pub status: String,
    /// Units filled.
    #[serde(default)]
    pub filled_qty: i64,
    /// The average fill price, once filled.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "flinttrade_core::journal::money::wire::option"
    )]
    pub avg_fill_px: Option<Decimal>,
    /// The strategy it came from, or the engine's own label for why.
    #[serde(default)]
    pub strategy: String,
    /// When it was placed (RFC 3339, UTC).
    pub created_at: String,
}

impl PracticeOrder {
    /// Whether the engine ended a crypto position with it, because the
    /// position's margin was gone.
    #[must_use]
    pub fn liquidated(&self) -> bool {
        self.strategy == flinttrade_core::practice::crypto::LIQUIDATION_STRATEGY
    }
}

/// [`route::PING`]'s answer: a bare document, not an [`Answer`]. The
/// download counters and the Ollama route's fields are not read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ping {
    /// `ok` while the process answers.
    pub status: String,
    /// When the engine answered (RFC 3339, IST).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    /// The Live-facing decision model: `ready`, `degraded` or `down`.
    pub decision_model: String,
    /// The Practice decision model, the same three words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_model_practice: Option<String>,
    /// Whether a Live qualification record exists for the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_model_live_qualified: Option<bool>,
    /// Why the decision model is not ready, as a code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_model_reason: Option<String>,
}

/// [`route::EXPERIMENTS`]'s data: one model run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Experiment {
    /// The run's id.
    pub id: String,
    /// What was run, on which data, graded by whom.
    pub manifest: ExperimentManifest,
    /// Its trials' ids, oldest first.
    #[serde(default)]
    pub trials: Vec<String>,
}

/// What a model run ran. Its config, digests and the data scope are not
/// read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperimentManifest {
    /// What made the run: `training`, `backtest` and others.
    pub producer: String,
    /// The model's role: `signal` and others.
    pub role: String,
    /// The model the run is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The training job that made the model, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub training_job: Option<String>,
    /// Who grades the forward test.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluator: Option<String>,
    /// The strategy the model serves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy: Option<ExperimentStrategy>,
    /// The data it ran on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<ExperimentData>,
}

/// The strategy in an [`ExperimentManifest`]; its source digest is not
/// read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentStrategy {
    /// Its name.
    pub name: String,
}

/// The data in an [`ExperimentManifest`]; its digest and scope are not
/// read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentData {
    /// Where it came from: `history` and others.
    pub source: String,
    /// Whether its provenance qualifies: `qualified` and others.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance_status: Option<String>,
}

/// [`route::TRIALS`]'s data: one trial of a model run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trial {
    /// The trial's id.
    pub id: String,
    /// The model run it belongs to.
    pub experiment_id: String,
    /// `completed`, `partial`, `failed`, `cancelled` or `unknown`.
    pub status: String,
    /// What it found.
    #[serde(default)]
    pub evidence: TrialEvidence,
}

/// A trial's evidence: a backtest's metrics (`stage` is `metrics`), a graded
/// forward test on the held-out window (`suite` is named), or why there is
/// none. The candidate's manifest repeated inside is not read.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TrialEvidence {
    /// `metrics` for a backtest's figures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    /// The figures, by name, as the engine sent each number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<BTreeMap<String, serde_json::Number>>,
    /// Whether the evidence qualifies the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qualified: Option<bool>,
    /// The frozen suite a forward test was graded on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suite: Option<String>,
    /// The figures the engine could not read as numbers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonfinite_metrics: Option<Vec<String>>,
    /// The forward test's receipt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prospective: Option<Prospective>,
    /// Why there is no evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The receipt of a graded forward test; the candidate inside is not read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prospective {
    /// The grader's receipt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<String>,
}

/// [`route::ADOPTIONS`]'s data: one adoption and where it ended. The grant
/// and the event history are not read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Adoption {
    /// The adoption's id.
    pub id: String,
    /// What was asked.
    pub request: AdoptionRequest,
    /// `completed`, `refused`, `failed`, `unknown` and others.
    pub status: String,
    /// The last step it reached, such as `verified`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    /// Why it was refused or failed, in the engine's English.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The qualification it rested on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qualification: Option<Qualification>,
    /// The run before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior: Option<RunState>,
    /// The run after, once bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound: Option<RunState>,
}

/// What an [`Adoption`] asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdoptionRequest {
    /// The run to bind.
    pub run_id: String,
    /// The model's role.
    pub role: String,
    /// The model to bind.
    pub candidate: String,
    /// `adopt` or `rollback`.
    pub kind: String,
    /// The run's generation it expected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_generation: Option<i64>,
}

/// The qualification an [`Adoption`] rested on. Its identities are not
/// read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Qualification {
    /// The model it qualifies.
    pub candidate: String,
    /// For which role.
    pub role: String,
    /// Whether it qualifies.
    pub qualified: bool,
    /// Whether an independent grader made it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub independent: Option<bool>,
    /// The policy it was graded against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    /// The grader's receipt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<String>,
    /// When it stops counting (seconds since the Unix epoch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until: Option<f64>,
}

/// A run's state around an [`Adoption`]. Its risk fingerprint, frontier
/// and protection id are not read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunState {
    /// The run.
    pub run_id: String,
    /// The model's role.
    pub role: String,
    /// `paper` for Practice, `live` for Live.
    pub environment: String,
    /// The run's generation.
    pub generation: i64,
    /// The model bound to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<String>,
    /// Whether it may enter new positions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries_armed: Option<bool>,
}

/// One page of [`route::EXPERIMENTS`] as a list: model runs, newest first.
/// The engine lists only the runs this session may read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperimentPage {
    /// The page's runs.
    pub experiments: Vec<ExperimentSummary>,
    /// How many runs the session may read in all.
    pub total: u64,
    /// The most rows the page could hold.
    pub limit: u64,
    /// Where the page starts.
    pub offset: u64,
}

/// One model run in [`ExperimentPage`]. Every field but the id may be
/// missing; the engine sends each as `null` then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentSummary {
    /// The run's id, the one [`route::experiment`] reads.
    pub id: String,
    /// What made the run: `training`, `backtest` and others.
    pub producer: Option<String>,
    /// The model's role.
    pub role: Option<String>,
    /// The strategy's name.
    pub strategy: Option<String>,
    /// The model, or `none` for a backtest of a plain strategy.
    pub model: Option<String>,
    /// The Practice run it was made for.
    pub run_id: Option<String>,
    /// The instrument.
    pub symbol: Option<String>,
    /// Its exchange.
    pub exchange: Option<String>,
    /// The bar interval, such as `5m`.
    pub interval: Option<String>,
    /// The first day (`YYYY-MM-DD`).
    pub start_date: Option<String>,
    /// The last day (`YYYY-MM-DD`).
    pub end_date: Option<String>,
    /// The capital it started with, as the engine's decimal text.
    pub initial_capital: Option<String>,
    /// Where the data came from.
    pub data_source: Option<String>,
    /// The recorded dataset's manifest, when it ran on one.
    pub data_manifest_id: Option<String>,
    /// Whether the data's provenance qualifies.
    pub provenance_status: Option<String>,
    /// How many trials it has.
    pub trial_count: u64,
    /// Its newest trial, when it has one.
    pub latest_trial: Option<LatestTrial>,
}

/// The newest trial of an [`ExperimentSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LatestTrial {
    /// Its id.
    pub id: String,
    /// `completed`, `partial`, `failed`, `cancelled` or `unknown`.
    pub status: String,
}

/// One page of [`route::ADOPTIONS`] as a list: adoptions, newest first.
/// The engine lists only the adoptions this session may read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdoptionPage {
    /// The page's adoptions.
    pub adoptions: Vec<AdoptionSummary>,
    /// How many adoptions the session may read in all.
    pub total: u64,
    /// The most rows the page could hold.
    pub limit: u64,
    /// Where the page starts.
    pub offset: u64,
}

/// One adoption in [`AdoptionPage`]. Every field but the id may be `null`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdoptionSummary {
    /// The adoption's id, the one [`route::adoption`] reads.
    pub id: String,
    /// The run it binds.
    pub run_id: Option<String>,
    /// The model's role.
    pub role: Option<String>,
    /// The model it binds.
    pub candidate: Option<String>,
    /// `adopt` or `rollback`.
    pub kind: Option<String>,
    /// The run's generation it expected.
    pub expected_generation: Option<i64>,
    /// `completed`, `refused`, `failed`, `unknown` and others.
    pub status: Option<String>,
    /// The last step it reached.
    pub phase: Option<String>,
    /// Why it was refused or failed, in the engine's English, at most 240
    /// characters.
    pub reason: Option<String>,
}

/// One page of [`route::RETRAINING`]: retraining attempts, newest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrainingPage {
    /// The page's attempts.
    pub attempts: Vec<RetrainAttempt>,
    /// How many attempts the engine holds.
    pub total: u64,
    /// The most rows the page could hold.
    pub limit: u64,
    /// Where the page starts.
    pub offset: u64,
}

/// One signal-model retraining attempt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrainAttempt {
    /// When it ran (RFC 3339, IST).
    pub timestamp: String,
    /// The instrument.
    pub symbol: String,
    /// Its exchange.
    pub exchange: String,
    /// Accuracy on the training rows, 0 to 1, to four places.
    pub train_accuracy: serde_json::Number,
    /// Accuracy on the held-back rows, 0 to 1, to four places.
    pub test_accuracy: serde_json::Number,
    /// Whether the new model replaced the old one.
    pub accepted: bool,
    /// Why, in the engine's English.
    pub reason: String,
    /// How long it took, in seconds.
    pub duration_seconds: serde_json::Number,
    /// Whether the data had drifted.
    pub drift_detected: bool,
    /// How far, 0 to 1.
    pub drift_score: serde_json::Number,
    /// Whether the attempt ran to its end.
    pub completed: bool,
}

/// One page of [`route::MODEL_FILES`]: saved models by file name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFilePage {
    /// The page's models.
    pub models: Vec<ModelFile>,
    /// How many saved models the engine found.
    pub total: u64,
    /// The most rows the page could hold.
    pub limit: u64,
    /// Where the page starts.
    pub offset: u64,
}

/// One saved model and what is beside it. No path is given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFile {
    /// The file's name.
    pub name: String,
    /// `joblib` for a saved model, `bundle` for a retrained signal bundle.
    pub kind: String,
    /// When the file was last written (RFC 3339, IST).
    pub modified_at: Option<String>,
    /// Whether `<name>.onnx` is beside it.
    pub onnx: bool,
    /// The model copy beside it: `perpetual` (`<name>.perpetual.json`, the
    /// signal model's own text), `onnx`, or none. Absent from engines that
    /// wrote only ONNX copies.
    #[serde(default)]
    pub copy: Option<String>,
    /// Whether `<name>.manifest.json` is beside it.
    pub manifest: bool,
    /// `ok`, `missing` or `invalid`.
    pub manifest_check: String,
    /// Why an invalid manifest failed, as a code.
    pub reason: Option<String>,
    /// The model's kind, from an `ok` manifest.
    pub model_kind: Option<String>,
    /// How many features it reads, from an `ok` manifest.
    pub feature_count: Option<u64>,
    /// The labels it gives, from an `ok` manifest.
    pub labels: Option<Vec<String>>,
}

/// [`route::LIVE_QUALIFICATION`]'s data: the record the engine holds and
/// whether it ran out. Whether Live is admitted now is [`Ping`]'s
/// `decision_model_live_qualified`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveQualification {
    /// Whether a qualification suite is set up.
    pub configured: bool,
    /// How many cases the suite has.
    pub case_count: u64,
    /// How long a record counts, in seconds, when a suite is set up.
    pub max_age_seconds: Option<serde_json::Number>,
    /// The record held, if any.
    pub record: Option<HeldQualification>,
    /// Whether the record ran out; `null` with no record.
    pub expired: Option<bool>,
    /// When it runs out (RFC 3339, IST), while it has not.
    pub expires_at: Option<String>,
}

/// The record in [`LiveQualification`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldQualification {
    /// The decision model's revision it qualified.
    pub model_revision: Option<String>,
    /// The policy's revision.
    pub policy_revision: Option<String>,
    /// The source's revision.
    pub source_revision: Option<String>,
    /// The configuration's revision.
    pub config_revision: Option<String>,
    /// Whether it qualified.
    pub qualified: bool,
    /// How many cases it ran.
    pub case_count: Option<u64>,
}

/// [`route::KILL_SWITCH`]'s data.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KillSwitchPage {
    /// Whether it is on.
    pub is_active: bool,
    /// Whether the engine could read its saved record of it.
    #[serde(default)]
    pub readable: bool,
    /// It is still closing what is open.
    #[serde(default)]
    pub closing: bool,
    /// What the Practice account still holds; `None` when it can't be read.
    #[serde(default)]
    pub practice: Option<KillSwitchLeft>,
    /// Whether every Live account closed with it is flat; `None` when Live
    /// had no part.
    #[serde(default)]
    pub live_closed: Option<bool>,
    /// What turning it off needs: `pin`, or `live` when Live accounts were
    /// closed with it.
    #[serde(default)]
    pub reset_needs: Option<String>,
}

/// [`route::AI_PERMISSION`]'s data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiPermissionPage {
    /// The permission given last, until it is ended.
    #[serde(default)]
    pub permission: Option<AiPermission>,
    /// The newest changes of it first; `None` when they can't be read or the
    /// engine keeps none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<Vec<AiPermissionChange>>,
    /// The engine's day (IST).
    #[serde(with = "iso_day")]
    pub today: time::Date,
    /// The last day one may be given for now.
    #[serde(with = "iso_day")]
    pub latest: time::Date,
}

/// Which AI may trade Live, on which account and until when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiPermission {
    /// The AI.
    pub ai: Ai,
    /// The broker: `upstox`.
    pub broker: String,
    /// The account's id at the broker. A client shows it masked.
    pub account_id: String,
    /// The last day it may open anything (IST).
    #[serde(with = "iso_day")]
    pub until: time::Date,
    /// It still may today; after its last day the AI only closes and
    /// cancels.
    pub in_force: bool,
}

/// One change of AI's Live permission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiPermissionChange {
    /// What was done.
    pub event: AiPermissionEvent,
    /// The AI.
    pub ai: Ai,
    /// The broker: `upstox`.
    pub broker: String,
    /// The account's id at the broker. A client shows it masked.
    pub account_id: String,
    /// The last day it was given for (IST).
    #[serde(with = "iso_day")]
    pub until: time::Date,
    /// When, in milliseconds since the Unix epoch, where known.
    #[serde(default)]
    pub at_ms: Option<i64>,
}

/// What was done to AI's Live permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiPermissionEvent {
    /// It was given, in place of any other.
    Given,
    /// The kill switch ended it.
    KillSwitch,
    /// It was taken away.
    #[serde(other)]
    Stopped,
}

/// One of FlintTrade's AIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ai {
    /// The cloud model, through the owner's ChatGPT sign-in with Codex.
    Codex,
    /// The local model in Unsloth Studio.
    Studio,
}

impl Ai {
    /// Both.
    pub const ALL: [Self; 2] = [Self::Codex, Self::Studio];

    /// Its name on [`route::AI_PERMISSION`].
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Studio => "studio",
        }
    }
}

/// What an account still holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KillSwitchLeft {
    /// Open positions.
    pub positions: u64,
    /// Resting orders.
    pub orders: u64,
}

/// [`route::ORDER_LIMITS`]'s data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderLimitsPage {
    /// Each limit in force, by name: a count as a number, a percentage or
    /// rupees as decimal text.
    pub limits: BTreeMap<String, LimitValue>,
    /// What each limit is called and may be, by name.
    pub ranges: BTreeMap<String, LimitRange>,
    /// The Practice account's day against the two loss steps.
    pub practice_day: LossDay,
    /// The Live accounts the person paused, as `broker:account`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paused_accounts: Vec<String>,
}

/// One limit's value, read exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LimitValue(#[serde(with = "flinttrade_core::journal::money::wire")] pub Decimal);

/// What one limit is called and may be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitRange {
    /// Its name in words.
    pub label: String,
    /// The least it may be.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub least: Decimal,
    /// The most it may be.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub most: Decimal,
    /// Whether it is a whole number.
    pub whole: bool,
}

/// An account's day against the two loss steps, in rupees.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LossDay {
    /// The money the day began with.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub opening: Decimal,
    /// The day's P&L.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub pnl: Decimal,
    /// The loss at which new entries stop; `None` when that step is off.
    pub pauses_at_loss: Option<LimitValue>,
    /// The loss at which everything is closed; `None` when that step is off.
    pub closes_at_loss: Option<LimitValue>,
    /// Whether new entries are stopped today.
    pub paused: bool,
    /// Whether everything was closed today.
    pub closed: bool,
}
