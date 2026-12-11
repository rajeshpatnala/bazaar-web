//! LIVE slice 0b, AC-05: in 0b an `IdeaId` comes only from a snapshot; it cannot be built from
//! text at all. Slice 0 adds `IdeaId::parse` with its `TryFrom<String>` and `Deserialize`
//! (AC-08) and DELETES this file in the same change.

#![allow(clippy::unwrap_used)]

use std::str::FromStr;

use bazaar_core::recommendation::IdeaId;

/// Compile-time: `f` is ambiguous, so this file stops compiling, if the id gains any of these
/// conversions or decoding, derived or written by hand.
#[test]
fn idea_id_cannot_be_built_from_text_ac5() {
    macro_rules! must_not_impl {
        ($($bound:tt)+) => {{
            trait Absent<A> {
                fn f() {}
            }
            impl<T> Absent<()> for T {}
            impl<T: $($bound)+> Absent<u8> for T {}
            <IdeaId as Absent<_>>::f();
        }};
    }
    must_not_impl!(serde::de::DeserializeOwned);
    must_not_impl!(TryFrom<String>);
    must_not_impl!(for<'a> TryFrom<&'a str>);
    must_not_impl!(From<String>);
    must_not_impl!(for<'a> From<&'a str>);
    must_not_impl!(FromStr);
}

/// An inherent constructor has no trait to test for, so the source is read: no `parse`, and no
/// public function of the id's own `impl` takes text.
#[test]
fn idea_id_has_no_text_constructor_ac5() {
    let prod = include_str!("../src/recommendation.rs")
        .split("#[cfg(test)]")
        .next()
        .unwrap();
    assert!(!prod.contains("fn parse"), "id parsing is slice 0");
    for block in prod.split("\nimpl IdeaId {").skip(1) {
        let body = block.split("\n}").next().unwrap();
        for line in body.lines().filter(|l| l.trim_start().starts_with("pub")) {
            assert!(
                !line.contains("-> Self") && !line.contains("IdeaId"),
                "public constructor on IdeaId: {line}"
            );
        }
    }
}
