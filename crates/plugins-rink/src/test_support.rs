//! Test-only helpers shared by the crate's test modules.
//!
//! Unit-test helpers have to live under `src` to reach the crate's private items. The module is
//! declared under `#[cfg(test)]` in `lib.rs`, and the file-level gate below keeps it out of
//! production builds on its own.

#![cfg(test)]

use std::sync::Arc;
use std::time::Duration;

use coinmarketcap::Client as CmcClient;
use zeta_cache::TtlCache;
use zeta_http::HttpConfig;
use zeta_test_support::wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use crate::Rink;
use crate::actor::Rewrite;
use crate::currency::{self, build_context};

/// Evaluates `line` through the actor, panicking if it has stopped.
pub(crate) async fn evaluate(rink: &Rink, line: &str, rewrite: Rewrite) -> String {
    rink.eval_and_format(line, rewrite)
        .await
        .expect("the rink actor must be running")
}

/// A minimal live currency dataset: USD, DKK and JPY against the bundled euro, plus a
/// Bitcoin substance so the subunit expressions resolve.
pub(crate) const TEST_CURRENCY_DATA: &str = r#"[
    {
        "name": "USD",
        "doc": null,
        "category": "currencies",
        "type": "unit",
        "expr": "2 EUR"
    },
    {
        "name": "DKK",
        "doc": null,
        "category": "currencies",
        "type": "unit",
        "expr": "(1 / 7.4752) EUR"
    },
    {
        "name": "JPY",
        "doc": null,
        "category": "currencies",
        "type": "unit",
        "expr": "(1 / 170.52) EUR"
    },
    {
        "name": "BTC",
        "doc": null,
        "category": "currencies",
        "type": "unit",
        "expr": "price of bitcoin"
    },
    {
        "name": "bitcoin",
        "doc": "Properties of the global Bitcoin network.",
        "category": "currencies",
        "type": "substance",
        "symbol": null,
        "properties": [
            {
                "name": "price",
                "doc": "Current market price of 1 BTC.",
                "category": "currencies",
                "inputName": "bitcoin",
                "input": "1",
                "outputName": "bitcoin",
                "output": "65000 USD"
            }
        ]
    }
]"#;

/// Builds a CoinMarketCap client configuration for the tests.
pub(crate) fn test_client_options() -> coinmarketcap::ClientOptions {
    coinmarketcap::ClientOptions::default()
}

/// A ranked cryptocurrency listing fixture: Ethereum and a faked euro coin, plus a symbol
/// rink's loader would reject.
pub(crate) const TEST_LISTINGS_DATA: &str = r#"{
    "data": [
        {
            "id": 1027,
            "name": "Ethereum",
            "symbol": "ETH",
            "slug": "ethereum",
            "cmc_rank": 2,
            "quote": [
                {
                    "id": 2781,
                    "symbol": "USD",
                    "price": 2650.32,
                    "last_updated": "2026-09-29T11:13:00.000Z"
                }
            ]
        },
        {
            "id": 8017,
            "name": "1inch",
            "symbol": "1INCH",
            "slug": "1inch",
            "quote": [
                {
                    "id": 2781,
                    "symbol": "USD",
                    "price": 0.31
                }
            ]
        },
        {
            "id": 1,
            "name": "Fake Euro",
            "symbol": "EUR",
            "slug": "fake-euro",
            "quote": [
                {
                    "id": 2781,
                    "symbol": "USD",
                    "price": 1.2
                }
            ]
        }
    ],
    "status": {
        "timestamp": "2026-09-29T11:13:55.525Z",
        "error_code": "0",
        "error_message": null,
        "elapsed": 12,
        "credit_count": 1
    }
}"#;

/// Builds and spawns a plugin with a bundled-only context, the given HTTP client, and the
/// currency dataset fetched from `currency_url`.
fn build_plugin(client: Option<zeta_http::reqwest::Client>, currency_url: String) -> Rink {
    let mut rink = Rink {
        engine: Some(build_context(None, None).unwrap()),
        actor: None,
        currency: Arc::new(TtlCache::new(Duration::from_mins(10))),
        refresh_task: None,
        client,
        cmc: None,
        currency_url,
        crypto_enabled: true,
    };

    rink.spawn_actor();

    rink
}

/// Builds a plugin with a bundled-only context, with currency fetching enabled and pointed
/// at `url` when given.
pub(crate) fn test_plugin(url: Option<String>) -> Rink {
    build_plugin(
        Some(zeta_http::build_client(&HttpConfig::default())),
        url.unwrap_or_else(|| currency::CURRENCY_URL.to_string()),
    )
}

/// Builds a plugin with currency fetching disabled.
pub(crate) fn offline_plugin() -> Rink {
    build_plugin(None, currency::CURRENCY_URL.to_string())
}

/// Starts a wiremock server serving `body` at `route` with `status`.
async fn mock_json_server(route: &str, body: &str, status: u16) -> MockServer {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path(route))
        .respond_with(ResponseTemplate::new(status).set_body_string(body))
        .mount(&server)
        .await;

    server
}

/// Starts a wiremock server serving `TEST_CURRENCY_DATA` at the currency path.
pub(crate) async fn currency_server(status: u16) -> MockServer {
    mock_json_server("/data/currency.json", TEST_CURRENCY_DATA, status).await
}

/// Starts a wiremock server serving `TEST_LISTINGS_DATA` at the CoinMarketCap listings
/// path.
pub(crate) async fn listings_server(status: u16) -> MockServer {
    mock_json_server(
        "/v3/cryptocurrency/listings/latest",
        TEST_LISTINGS_DATA,
        status,
    )
    .await
}

/// Builds a plugin whose CoinMarketCap client issues requests against the returned
/// listings server, with the fiat dataset served by the returned fiat server.
///
/// The servers travel with the plugin because dropping a `MockServer` returns it to
/// wiremock's pool, where another test can acquire it: the pooled server is reset,
/// unmounting these mocks, and this plugin's requests would then be recorded against
/// whichever test happened to borrow it.
pub(crate) async fn plugin_with_listings(status: u16) -> (Rink, MockServer, MockServer) {
    let fiat_server = currency_server(200).await;
    let listings_server = listings_server(status).await;

    let mut rink = test_plugin(Some(format!("{}/data/currency.json", fiat_server.uri())));
    rink.cmc = Some(Arc::new(
        CmcClient::try_new_with_base(
            "test-api-key",
            &test_client_options(),
            &listings_server.uri(),
        )
        .unwrap(),
    ));

    (rink, fiat_server, listings_server)
}
