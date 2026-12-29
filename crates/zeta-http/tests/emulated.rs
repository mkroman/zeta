//! The `http.client` span contract of the browser-emulated client, exercised in its own test
//! binary for the same callsite-caching reason as `client_spans.rs`.

#![cfg(feature = "emulated")]

use tracing_subscriber::prelude::*;

use zeta_http::emulated::{ResponseError, builder, send, text_with_headers};
use zeta_http::wreq;
use zeta_test_support::SpanRecorder;
use zeta_test_support::wiremock::{Mock, MockServer, ResponseTemplate, matchers::any};

/// Builds the browser-emulated client the helpers are exercised with.
fn client() -> wreq::Client {
    builder(None)
        .expect("the default emulation builds")
        .build()
        .expect("the emulated client builds")
}

/// Starts a one-shot raw TCP server that answers one request with `status_line`, promises 1024
/// bytes of body and closes after sending only `short`, so the body read fails mid-response.
fn truncated_body_address(status_line: &str) -> std::net::SocketAddr {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("address");
    let status_line = status_line.to_owned();

    std::thread::spawn(move || {
        use std::io::{Read as _, Write as _};

        let (mut stream, _) = listener.accept().expect("accept");

        // Drain the request before replying: closing a socket with unread bytes in its
        // receive buffer sends an RST instead of a FIN, which would race with — and
        // sometimes destroy — the response written below.
        let mut request = Vec::new();
        let mut chunk = [0_u8; 512];

        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            let read = stream.read(&mut chunk).expect("read");

            if read == 0 {
                break;
            }

            request.extend_from_slice(&chunk[..read]);
        }

        // Promise more bytes than are sent, then hang up: the body read fails mid-response.
        let response = format!("HTTP/1.1 {status_line}\r\ncontent-length: 1024\r\n\r\nshort");
        stream.write_all(response.as_bytes()).expect("write");
    });

    address
}

#[tokio::test]
async fn text_with_headers_returns_headers_and_body_of_a_successful_response() {
    let server = MockServer::start().await;

    Mock::given(any())
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("set-cookie", "csrftoken=abc123; Path=/")
                .set_body_string("<html>hello</html>"),
        )
        .mount(&server)
        .await;

    let recorder = SpanRecorder::default();
    let subscriber = tracing_subscriber::registry().with(recorder);
    let _guard = tracing::subscriber::set_default(subscriber);

    let response = send(client().get(server.uri()))
        .await
        .expect("200 response");
    let (headers, body) = text_with_headers(response)
        .await
        .expect("the body should be readable");

    assert_eq!(body, "<html>hello</html>");
    assert_eq!(
        headers
            .get(wreq::header::SET_COOKIE)
            .expect("the response header should be preserved"),
        "csrftoken=abc123; Path=/"
    );
}

#[tokio::test]
async fn a_failed_body_read_is_recorded_on_the_client_span() {
    let address = truncated_body_address("200 OK");

    let recorder = SpanRecorder::default();
    let subscriber = tracing_subscriber::registry().with(recorder.clone());
    let _guard = tracing::subscriber::set_default(subscriber);

    let response = send(client().get(format!("http://{address}/")))
        .await
        .expect("200 response");
    let error = text_with_headers(response)
        .await
        .expect_err("the body read must fail");

    assert!(
        matches!(error, ResponseError::Request(_)),
        "expected a request error, got: {error:?}"
    );

    let spans = recorder.spans();
    let span = spans
        .iter()
        .find(|span| span.name() == "http.client")
        .expect("the client span should be recorded");

    assert_eq!(span.field("http.response.status_code"), Some("200"));
    assert_eq!(span.field("error.type"), Some("other"));
}
