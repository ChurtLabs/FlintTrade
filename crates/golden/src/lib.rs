//! Golden contracts for the move to Rust.
//!
//! `record` sits in front of a running backend as a reverse proxy and writes
//! every HTTP request and WebSocket session it carries to a cassette (JSON
//! Lines). `replay` sends those requests to another backend, today's or a
//! Rust route, and reports every response that is not the same once
//! run-specific values are masked. A Rust route is done when it replays its
//! cassettes the same. See docs/RUST.md.
//!
//! This tool is temporary: it retires once Python is gone (Phase 10).

pub mod cassette;
pub mod normalize;
pub mod record;
pub mod replay;
pub mod scrub;
