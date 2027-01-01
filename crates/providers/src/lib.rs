//! How FlintTrade asks an AI provider one question and reads its answer.
//!
//! Each company has its own request and its own way to say that an answer was
//! refused or cut short. This crate writes the requests and reads the
//! answers; the host sends them. It has no input or output of its own.
//!
//! - [`place`]: where a provider is, and which address the user may type.
//! - [`ask`]: the requests, with the user's key only ever in a header.
//! - [`answer`]: what came back: a whole answer, or the one reason there is
//!   none.
//! - [`fit`]: whether a model fits on the user's computer.
//!
//! The requests follow each provider's own pages as read on 1 January 2027.
//! No real account was used, so each one is tried only against pretend
//! servers until a user connects their own.

pub mod answer;
pub mod ask;
pub mod fit;
pub mod place;
