//! The canonical parameter text a run's evidence is keyed by, and its SHA-256 (AC-56). The only
//! place the hash is computed; a caller never supplies it.
//!
//! One set is `key=value` pairs sorted by key and joined by `,`, decimals normalised, no spaces.
//! Several sets (walk-forward) are their distinct texts, sorted and joined by `;`.

use std::collections::BTreeMap;

use bazaar_backtest::provenance::hash_hex;
use rust_decimal::Decimal;

use super::error::{AssembleError, ParamRule};

/// A key or value holding one of these would make the text ambiguous.
const SEPARATORS: [char; 3] = [',', ';', '='];

/// One set's canonical text and its pairs in that text's order, values normalised.
fn canonical(set: &[(String, String)]) -> Result<(String, Vec<(String, String)>), AssembleError> {
    let mut pairs = BTreeMap::new();
    for (key, value) in set {
        let refused = |rule| AssembleError::Param {
            key: key.clone(),
            rule,
        };
        if key.is_empty() {
            return Err(refused(ParamRule::EmptyKey));
        }
        if [key, value].iter().any(|s| s.contains(SEPARATORS)) {
            return Err(refused(ParamRule::Separator));
        }
        let blank = |s: &String| s.chars().any(|c| c.is_whitespace() || c.is_control());
        if blank(key) || blank(value) {
            return Err(refused(ParamRule::Whitespace));
        }
        // Only a plain decimal (`-`, digits, at most one `.`) is normalised, by exact parse: a
        // value with more digits than a Decimal holds, or any other form (`1_0`, `+5`, `1e3`),
        // stays as written, never rewritten into another value.
        let digits = value.strip_prefix('-').unwrap_or(value);
        let plain = digits.split('.').count() <= 2
            && digits.chars().any(|c| c.is_ascii_digit())
            && digits.chars().all(|c| c.is_ascii_digit() || c == '.');
        let value = Decimal::from_str_exact(value)
            .ok()
            .filter(|_| plain)
            .map_or_else(|| value.clone(), |d| d.normalize().to_string());
        // Never last-one-wins, even when both values agree.
        if pairs.insert(key.as_str(), value).is_some() {
            return Err(refused(ParamRule::DuplicateKey));
        }
    }
    let text: Vec<String> = pairs.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let pairs = pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    Ok((text.join(","), pairs))
}

/// The distinct canonical sets of `sets`, keyed and ordered by their text: 1.5 and 1.50 are one
/// set. Every set is checked before anything is returned. Private until slice 15a's walk-forward
/// reads the sets.
///
/// # Errors
/// As [`params_text`].
fn canonical_sets(
    sets: &[Vec<(String, String)>],
) -> Result<BTreeMap<String, Vec<(String, String)>>, AssembleError> {
    if sets.is_empty() {
        return Err(AssembleError::InvalidRequest { field: "params" });
    }
    sets.iter().map(|s| canonical(s)).collect()
}

/// The canonical text of the parameter sets a run tried: one set for a plain run, each
/// walk-forward set otherwise. Every set is checked before anything is returned.
///
/// # Errors
/// `Param` naming the key for a blank key, a repeated key, whitespace or a control character, or
/// a key or value holding `,`, `;` or `=`; `InvalidRequest { field: "params" }` for no sets at
/// all, so "nothing tried" never shares the hash of one parameterless set.
pub fn params_text(sets: &[Vec<(String, String)>]) -> Result<String, AssembleError> {
    let texts: Vec<String> = canonical_sets(sets)?.into_keys().collect();
    Ok(texts.join(";"))
}

/// SHA-256 of the canonical text, 64 lowercase hex digits (the provenance `hash_hex`, CR-309-2).
#[must_use]
pub fn params_sha256(text: &str) -> String {
    hash_hex(text.as_bytes())
}

#[cfg(test)]
#[allow(clippy::panic)]
mod tests {
    use super::*;

    fn refused(key: &str, value: &str) -> (String, ParamRule) {
        match params_text(&[vec![(key.to_owned(), value.to_owned())]]) {
            Err(AssembleError::Param { key, rule }) => (key, rule),
            other => panic!("{key:?}={value:?}: {other:?}"),
        }
    }

    #[test]
    fn whitespace_or_control_in_a_key_or_value_is_refused_naming_the_key() {
        for (key, value) in [("a b", "1"), ("k", " 1"), ("k\n", "1"), ("k", "1\u{7}")] {
            assert_eq!(refused(key, value), (key.to_owned(), ParamRule::Whitespace));
        }
    }

    #[test]
    fn only_a_plain_decimal_is_normalised() {
        let text = |v: &str| params_text(&[vec![("n".to_owned(), v.to_owned())]]).ok();
        for (given, want) in [("-1.50", "n=-1.5"), (".50", "n=0.5"), ("10.", "n=10")] {
            assert_eq!(text(given).as_deref(), Some(want), "{given}");
        }
        for kept in ["1_0", "+5", "1e3", "1.2.3", "-", "."] {
            assert_eq!(text(kept), Some(format!("n={kept}")), "{kept}");
        }
    }

    /// SEC-309-1: "nothing tried" must not share the hash of one parameterless set.
    #[test]
    fn params_text_refuses_an_empty_list_of_sets() {
        assert!(
            matches!(
                params_text(&[]),
                Err(AssembleError::InvalidRequest { field: "params" })
            ),
            "{:?}",
            params_text(&[])
        );
        assert_eq!(params_text(&[vec![]]).ok().as_deref(), Some(""));
    }

    #[test]
    fn the_refusal_message_escapes_the_key() {
        let e = AssembleError::Param {
            key: "k\u{1b}[2J".into(),
            rule: ParamRule::Whitespace,
        };
        assert!(!e.to_string().chars().any(char::is_control), "{e}");
    }
}
