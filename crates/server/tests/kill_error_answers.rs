//! LIVE slice 43c, AC-437: the two `ApiError` additions, through the public API. No route uses
//! them until 43b.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::{
    body::Body,
    extract::FromRequest,
    http::{Request, header},
};
use bazaar_execution::{killswitch::ReleaseError, pipeline::PipelineError};
use bazaar_server::error::ApiError;
use serde::Deserialize;

const MARK: &str = "ZZSECRET";

/// A strict body like the release one; the number makes serde quote a wrong string value.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct Strict {
    phrase: String,
    count: u32,
}

#[test]
fn count_changed_is_409_kill_switch_changed() {
    for e in [
        PipelineError::CountChanged,
        PipelineError::Release(ReleaseError::CountChanged),
    ] {
        let api = ApiError::from(e);
        assert_eq!(api, ApiError::KillSwitchChanged);
        assert_eq!(api.status().as_u16(), 409);
        let p = api.problem();
        assert_eq!(p.status, 409);
        assert_eq!(p.code, "kill_switch_changed");
        assert_eq!(p.type_, "urn:bazaar:problem:kill_switch_changed");
        assert!(
            p.detail.contains("Nothing was released; it stays engaged"),
            "{}",
            p.detail
        );
    }
}

/// One refused body: (body, listed fields, status, code, named fields).
type Case<'a> = (&'a str, &'a [&'a str], u16, &'a str, &'a [&'a str]);

/// AC-437: sent text is never echoed, whichever way the body is refused.
#[tokio::test]
async fn body_rejection_never_echoes_sent_text() {
    let both: &[&str] = &["phrase", "count"];
    let phrase_only: &[&str] = &["phrase"];
    let cases: [Case<'_>; 6] = [
        // unknown key
        (
            r#"{"phrase":"x","count":1,"ZZSECRET":1}"#,
            both,
            422,
            "validation_error",
            &[],
        ),
        // unknown key shaped like a listed field
        (
            r#"{"phrase":"x","count":1,"count: ZZSECRET":1}"#,
            both,
            422,
            "validation_error",
            &[],
        ),
        // wrong-type value in a listed field
        (
            r#"{"phrase":"x","count":"ZZSECRET"}"#,
            both,
            422,
            "validation_error",
            &["count"],
        ),
        // the same value, field not listed
        (
            r#"{"phrase":"x","count":"ZZSECRET"}"#,
            phrase_only,
            422,
            "validation_error",
            &[],
        ),
        // object where a string belongs
        (
            r#"{"phrase":{"ZZSECRET":"ZZSECRET"},"count":1}"#,
            both,
            422,
            "validation_error",
            &["phrase"],
        ),
        // broken syntax
        (r#"{"phrase":"ZZSECRET""#, both, 400, "bad_request", &[]),
    ];
    for (body, fields, status, code, named) in cases {
        assert!(body.contains(MARK), "{body}");
        let req = Request::post("/")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let rejection = axum::Json::<Strict>::from_request(req, &())
            .await
            .expect_err("the body must be refused");
        let p = ApiError::from_json_rejection(&rejection, fields).problem();
        assert_eq!((p.status, p.code.as_str()), (status, code), "{body}");
        let got: Vec<&str> = p.errors.iter().map(|f| f.field.as_str()).collect();
        assert_eq!(got, named, "{body}");
        let wire = serde_json::to_string(&p).unwrap();
        assert!(!wire.contains(MARK), "{body} echoed in {wire}");
    }
}
