//! A JSON body rejection that names the missing or wrong-type field (release `engage_count`).

use super::{ApiError, FieldError};
use axum::extract::rejection::JsonRejection;

impl ApiError {
    /// A missing or wrong-type field of `fields` (declared names, never sent text) is a 422 naming
    /// it; anything else maps by status.
    #[must_use]
    pub fn from_json_rejection(r: &JsonRejection, fields: &[&'static str]) -> Self {
        let named = match r {
            JsonRejection::JsonDataError(_) => {
                let text = r.body_text();
                // An unknown key is shown as a path too, so a key like "phrase: " could pose as a field.
                let unknown = text.contains("unknown field");
                let text = if unknown { "" } else { text.as_str() };
                text.split_once("target type: ").and_then(|(_, rest)| {
                    fields.iter().copied().find(|f| {
                        rest.starts_with(&format!("missing field `{f}`"))
                            || rest.starts_with(&format!("{f}: "))
                    })
                })
            }
            _ => None,
        };
        match named {
            Some(field) => Self::Validation(vec![FieldError {
                field: field.to_owned(),
                message: "Required, as a string.".to_owned(),
            }]),
            None => Self::from_status(r.status()),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        extract::{FromRequest, Request},
        http::header,
    };
    use serde::Deserialize;

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Two {
        a: String,
        b: String,
    }

    /// Only a listed field is named; an unknown key (even "b: ") or bad syntax names none.
    #[tokio::test]
    async fn body_rejection_names_only_a_listed_field() {
        let (ab, a): (&[&str], &[&str]) = (&["a", "b"], &["a"]);
        for (body, list, want) in [
            (r#"{"a":"x"}"#, ab, "validation_error b"),
            (r#"{"a":"x","b":7}"#, ab, "validation_error b"),
            (r#"{"a":null,"b":"y"}"#, ab, "validation_error a"),
            (r#"{"a":"x"}"#, a, "validation_error "),
            (r#"{"a":"x","b":"y","b: ":1}"#, ab, "validation_error "),
            (r#"{"a":"#, ab, "bad_request "),
        ] {
            let req = Request::post("/").header(header::CONTENT_TYPE, "application/json");
            let req = req.body(Body::from(body)).unwrap();
            let r = axum::Json::<Two>::from_request(req, &()).await.unwrap_err();
            let p = ApiError::from_json_rejection(&r, list).problem();
            let named: Vec<_> = p.errors.into_iter().map(|f| f.field).collect();
            assert_eq!(format!("{} {}", p.code, named.join(",")), want, "{body}");
        }
    }
}
