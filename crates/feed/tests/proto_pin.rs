//! Pins `proto/MarketDataFeedV3.proto`, the source of `src/proto.rs`.
//!
//! `src/proto.rs` is checked in, not generated at build time. If Upstox
//! publishes a new `.proto` and it is copied in, this test fails until the
//! hash below is updated, which is the reminder to bring `src/proto.rs` in
//! line with it field for field.

use sha2::{Digest, Sha256};

const PINNED: &str = "ca76e4dd50639d9d994527c43978d74abca85950db4560c0a05c8097d683b9da";

#[test]
fn the_proto_is_the_one_the_types_were_written_from() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/proto/MarketDataFeedV3.proto");
    let text = std::fs::read(path).expect("the .proto is checked in");
    // Hash it with LF line ends, however the checkout wrote them.
    let text: Vec<u8> = text.into_iter().filter(|byte| *byte != b'\r').collect();
    let digest = Sha256::digest(&text);
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(
        hex, PINNED,
        "the .proto changed: update src/proto.rs, then this hash"
    );
}
