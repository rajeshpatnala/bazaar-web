//! AC-68: the one `POST`, the login's token exchange, against a mock server on 127.0.0.1.

use crate::kite::ApiErrorType;
use crate::kite::test_server::{Mock, MockServer, ResponseTemplate, method};

use super::*;

/// Values holding every character that would split or change a form field if left unencoded.
const FORM: [(&str, &str); 3] = [
    ("api_key", "k y"),
    ("request_token", "a&b=c+d%e"),
    ("checksum", "abc123"),
];

/// Written by hand, not with the encoder under test.
const ENCODED: &str = "api_key=k+y&request_token=a%26b%3Dc%2Bd%25e&checksum=abc123";

/// A client that WOULD retry, so "sent once" is not just `max_retries = 0`.
fn retrying(base: &str) -> KiteClient {
    let config = KiteSection {
        max_retries: 2,
        retry_base_ms: 50,
        retry_max_ms: 1000,
        ..local(base)
    };
    KiteClient::build(&config, Scheme::LoopbackHttp).unwrap()
}

async fn serve_post(response: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(response)
        .mount(&server)
        .await;
    server
}

async fn exchange(server: &MockServer) -> Result<Vec<u32>, KiteError> {
    retrying(&server.uri()).post_session_token(&FORM).await
}

#[tokio::test]
async fn post_session_token_wire_shape_sent_once() {
    let server = serve_post(ResponseTemplate::new(503)).await;

    let got = exchange(&server).await;

    assert_eq!(
        got,
        Err(KiteError::Upstream {
            status: 503,
            kind: ApiErrorType::Missing,
        })
    );
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1, "a POST is never repeated");
    let request = &requests[0];
    assert_eq!(request.method.as_str(), "POST");
    assert_eq!(request.url.path(), "/session/token");
    assert_eq!(request.url.query(), None);
    assert_eq!(std::str::from_utf8(&request.body).unwrap(), ENCODED);
    let values = |name: &str| -> Vec<&str> {
        let all = request.headers.get_all(name);
        all.iter().map(|v| v.to_str().unwrap()).collect()
    };
    assert_eq!(
        values("content-type"),
        ["application/x-www-form-urlencoded"]
    );
    assert_eq!(values("x-kite-version"), [shipped().api_version.as_str()]);
    assert_eq!(values("authorization"), Vec::<&str>::new());
}

#[tokio::test]
async fn post_session_token_unwraps_the_envelope() {
    let ok = r#"{"status":"success","data":[7]}"#;
    let server = serve_post(ResponseTemplate::new(200).set_body_string(ok)).await;
    assert_eq!(exchange(&server).await, Ok(vec![7]));

    let refused = r#"{"status":"error","error_type":"InputException","data":[7]}"#;
    let server = serve_post(ResponseTemplate::new(200).set_body_string(refused)).await;
    assert_eq!(
        exchange(&server).await,
        Err(KiteError::Rejected {
            status: 200,
            kind: ApiErrorType::Input,
        })
    );
}
