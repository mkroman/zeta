//! A client for the CoinMarketCap Pro API.
//!
//! This crate provides an asynchronous [`Client`] for the [CoinMarketCap](https://coinmarketcap.com)
//! Pro API: the cryptocurrency map and ranked listings, the fiat map, and per-coin quotes, with
//! the API key carried in a request header.
//!
//! ## Features
//!
//! - **`default-tls`** *(enabled by default)*: selects the default TLS backend (**`rustls`**
//!   with the post-quantum `aws-lc-rs` provider). Disable default features and enable
//!   **`rustls`** explicitly to choose the backend without compression.
//! - **`gzip`**, **`brotli`**, **`deflate`**, **`zstd`** *(all enabled by default)*:
//!   decompression of compressed responses.
//!
//! ## Quick Start
//!
//! ```rust,no_run
//! use coinmarketcap::Client;
//!
//! # async fn example() -> Result<(), coinmarketcap::Error> {
//! let client = Client::try_new("coinmarketcap api key")?;
//!
//! let listings = client.listings(100).await?;
//!
//! if let Some(bitcoin) = listings.iter().find(|listing| listing.symbol == "BTC") {
//!     println!("Bitcoin ranks {}", bitcoin.cmc_rank.unwrap_or(0));
//! }
//! # Ok(())
//! # }
//! ```

// Allow repetition of structure name instead of replacing with self as the output from
// rust-analyzer becomes more readable
mod client;
mod error;
pub mod model;

pub use client::Client;
pub use error::Error;
pub use model::{
    Coin, CoinQuery, DEFAULT_CURRENCY, Envelope, Fiat, FiatQuote, Listing, ListingQuote, QuoteData,
    Status,
};
pub use zeta_http::ClientOptions;
