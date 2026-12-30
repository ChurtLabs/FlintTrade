//! Problem and crash reports without personal data.
//!
//! A [`Report`] is built from a short list of facts, each with its own check,
//! so a name, an account, a symbol, an amount or a file path has no way in. A
//! crash is recorded by where our code failed, never by its message, which
//! could hold any of those. The user's note is cleaned by [`note::clean`], and
//! [`Report::text`] is both what the user is shown and exactly what is sent.
//!
//! [`Reports`] keeps them on the user's computer, with the user's choice of
//! when to send. Nothing here uses the network.

pub mod crash;
pub mod facts;
pub mod note;
mod reports;

pub use facts::{App, Broker, Facts, Mode, Screen};
pub use reports::{Choice, Kept, Report, ReportError, Reports, Settings};
