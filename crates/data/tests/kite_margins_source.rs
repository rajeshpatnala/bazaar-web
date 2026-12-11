//! LIVE slice 8b (AC-87): the margin source as other crates see it, and its feature record.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::Path;

use bazaar_core::ports::MarginSource;
use bazaar_core::secret::AccessToken;
use bazaar_data::kite::{KiteMargins, MarginUnknown};

fn is_margin_source<M: MarginSource>(_: &M) {}

fn borrowed_token_adapter_is_the_port(margins: &KiteMargins, token: &AccessToken) {
    is_margin_source(&margins.with_token(token));
}

fn is_error<E: std::error::Error + Send + Sync + 'static>() {}

/// Compiles only if the types are public and `with_token` gives the core port.
#[test]
fn ac87_kite_margins_is_a_public_margin_source() {
    let _: fn(&KiteMargins, &AccessToken) = borrowed_token_adapter_is_the_port;
    is_error::<MarginUnknown>();
}

#[test]
fn ac87_f3_record_describes_the_margin_source() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/features/F3-kite-data.md");
    let record = fs::read_to_string(path).unwrap();
    for word in ["KiteMargins", "MarginUnknown", "/margins/orders"] {
        assert!(record.contains(word), "F3 record does not mention {word}");
    }
}
