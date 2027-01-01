//! What the desk and the web client share, with no UI code.
//!
//! flinttrade-core holds codes, decimals and IST times and never formats
//! them. This crate turns them into what a person reads, once, so the native
//! desk and the web client say the same thing in the same way:
//!
//! - [`en_in`]: the en-IN formatter. Lakh and crore grouping, the ₹ sign,
//!   dates as 13 Dec 2026 and 24-hour IST times. One fixed locale needs no
//!   CLDR data, which keeps the web build small.
//! - [`words`]: every English word the app shows for a code, and the
//!   trading glossary, in one module.
//! - [`model`]: view models that panels draw from, such as the top bar and
//!   the order confirmation.
//! - [`theme`]: the desk's look as data. Five colour themes, six text
//!   sizes, five link colours, the typefaces and the corner radii.
//! - [`wire`]: the gateway's message types between the engine and a client.
//! - [`engine`]: what the engine's HTTP routes answer, as the desk reads
//!   them over this computer's loopback address during Phases 7 to 9.
//! - [`system`]: the System panel's view model, built from those answers.
//! - [`journal`]: the Journal screen's view model: the fills the engine
//!   journalled, their scores, the calendar and the day's note.
//! - [`brief`]: the morning brief's view model: what a local AI model made of
//!   the day's events and news.
//! - [`brokers`]: the Brokers section's view model: the broker accounts in
//!   the engine's vault and their sign-in state, the brokers FlintTrade
//!   has adapters for, and their rate limits, read only.
//! - [`company`]: the Company widget's view model: a share's results, its
//!   company's events, its delivery and the exchange's measures on it.
//! - [`scanner`]: the Scanner widget's view model: NSE's shares ranked by
//!   their live prices, and what narrows the list.
//! - [`flow`]: the Order flow widget's view model: what was bought and sold
//!   at each price, the trades and the five levels over time.
//! - [`practice`]: Practice on the desk: whether the engine's session is
//!   Practice, and the Practice account's funds, positions and orders.
//! - [`evaluation`]: the Evaluation window's view model: the decision
//!   model's state, the model runs and adoptions listed, a model run's
//!   backtest and forward test side by side, an adoption with its
//!   qualification evidence, the saved models' ONNX copies and manifests,
//!   signal retraining and the Live qualification record, read only.
//! - [`live_orders`]: a Live account's orders that need the person: those with
//!   no clear answer, and those whose stop or target is not at the exchange.
//! - [`studio`]: the Studio window's view model: the desk's connection to
//!   the Unsloth Studio the user runs, its address and whether the key was
//!   taken, and why not.
//! - [`assistant`]: the Assistant's view model: a chat with a model in the
//!   Studio the desk is connected to, its messages, models and status line.
//!   It has no tools and never places an order.
//! - [`training`]: the Studio window's Train tab: the training form and its
//!   checks against Studio's limits, the run's progress and loss, the GPU
//!   and the past runs. Training only makes a model.
//! - [`decision_model`]: the Studio window's Decision model tab: the
//!   models Unsloth Studio's Decision API serves, with size, fit on an 8 GB
//!   card, device, licence and GPU state, and what the one in use means for
//!   new orders and Live.
//! - [`models`]: the Studio window's Models tab: a GGUF model's
//!   quantisations, their fit on the graphics card, a download with its
//!   progress, loading one for the Assistant, and llama.cpp's updates,
//!   which never run in market hours.
//! - [`spoken`]: a notice as a voice should read it;
//! - [`media`]: the Studio window's Media tab: the speech models on
//!   Studio's computer, loading one on the processor, a recorded journal
//!   note turned into text, and which image, video and speech models
//!   Studio holds.
//!
//! Like the core, this crate does no input or output and builds for
//! WebAssembly, because the web client runs it in the browser.

pub mod agent;
pub mod ai_models;
pub mod arbitrage;
pub mod assistant;
pub mod automation;
pub mod basket_margin;
pub mod brief;
pub mod broker_charges;
pub mod broker_held;
pub mod broker_sign_in;
pub mod brokers;
pub mod charges;
pub mod company;
pub mod crypto;
pub mod crypto_options;
pub mod data;
pub mod dates;
pub mod decision_model;
pub mod documents;
pub mod en_in;
pub mod engine;
pub mod evaluation;
pub mod flow;
pub mod group_stops;
pub mod helper;
pub mod journal;
pub mod live_orders;
pub mod market;
pub mod meanings;
pub mod media;
pub mod model;
pub mod models;
pub mod option_test;
pub mod past;
pub mod position_exits;
pub mod practice;
pub mod price_alerts;
pub mod ready;
pub mod scanner;
pub mod spoken;
pub mod strategy_record;
pub mod studio;
pub mod system;
pub mod theme;
pub mod training;
pub mod upkeep;
pub mod wire;
pub mod words;
