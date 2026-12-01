//! Page fetch through the portcullis sidecar and document-head extraction.
//!
//! The sidecar returns the origin's body as one UTF-8 string (capped at two mebibytes), so the
//! response no longer needs a streaming channel: the request is asynchronous, and only the
//! tokenizer runs on the blocking pool because `html5ever`'s parser is synchronous CPU work.

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{BufferQueue, Tokenizer, TokenizerOpts};
use url::Url;

use super::sink::HeadSink;
use super::{Error, PageMetadata};
use crate::portcullis::Client;

/// Fetches `url` through the sidecar and extracts the metadata of its document head.
///
/// # Errors
///
/// Returns an error if the sidecar request fails, the origin answers with an unsuccessful
/// status, or the tokenizer task fails.
pub(crate) async fn fetch_metadata(client: &Client, url: &Url) -> Result<PageMetadata, Error> {
    let fetched = client.fetch(url).await?;

    if !(200..300).contains(&fetched.status) {
        return Err(Error::OriginStatus {
            status: fetched.status,
        });
    }

    Ok(tokio::task::spawn_blocking(move || extract(&fetched.body)).await?)
}

/// Tokenizes `html` and returns the metadata of its document head.
///
/// The sink stops capturing at the end of the head, but the tokenizer still walks the returned
/// body; the sidecar's two-mebibyte cap keeps that bounded.
#[must_use]
pub(super) fn extract(html: &str) -> PageMetadata {
    let tokenizer = Tokenizer::new(HeadSink::new(), TokenizerOpts::default());
    let queue = BufferQueue::default();
    queue.push_back(StrTendril::from_slice(html));

    let _ = tokenizer.feed(&queue);

    tokenizer.sink.into_metadata()
}
