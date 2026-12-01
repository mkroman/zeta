//! Posts the title and OpenGraph metadata of every linked page.
//!
//! Monitors messages for HTTP(s) URLs — including the `ttp`/`ttps` variants that are missing
//! their leading `h` — fetches each page through the local portcullis sidecar, and posts its
//! title and OpenGraph metadata to the channel. The sidecar presents the measured Firefox
//! transport and solves the challenges of bot-protected sites; the plugin asks for a
//! document-head-sized prefix and tokenizes that, so the first title does not wait for the whole
//! page.
//!
//! Response bodies are decoded as UTF-8 by the sidecar; byte sequences that are not valid
//! UTF-8 — including entire pages served in another encoding, e.g. ISO-8859-1 — are decoded
//! lossily.
//!
//! The implementation is split by concern: `fetch` filters the posted URLs and schedules the
//! fetches, `format` renders the reply, `metadata` extracts the metadata of the document head,
//! and `portcullis` calls the sidecar.

mod fetch;
mod format;
mod metadata;
mod portcullis;
#[cfg(test)]
mod tests;

use std::fmt;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tracing::{debug, warn};

use zeta_plugin::irc::{plain_reply, send_reply};
use zeta_plugin::{Client, Context, PluginCatalog, UrlEvent, ZetaError, plugin, plugin_err};
use zeta_url::RedactedUrlRef;

use self::fetch::{
    FETCH_CONCURRENCY, is_binary_url, is_catalog_handled, is_ignored_host, should_ignore,
};

/// Settings for the titles plugin, from its `[plugins.titles]` configuration section.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    /// Hosts whose URLs are left to dedicated plugins.
    ///
    /// Empty by default: the hosts that loaded plugins advertise through the plugin catalog
    /// (see [`Subscriptions::urls`](zeta_plugin::Subscriptions::urls)) are left alone without
    /// any configuration, including hosts of plugins added after this configuration was
    /// written.
    pub ignored_hosts: Vec<String>,
    /// The base URL of the portcullis sidecar that fetches pages.
    ///
    /// The sidecar must be reachable at this address; it presents the measured Firefox
    /// transport and runs the challenge scripts of bot-protected pages.
    pub portcullis_url: String,
    /// How long one page fetch may take, including a challenge solve.
    #[serde(with = "humantime_serde")]
    pub portcullis_timeout: Duration,
    /// The maximum length of a posted message, in characters.
    pub max_message_length: usize,
    /// The maximum length of a posted description, in characters.
    pub max_description_length: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ignored_hosts: Vec::new(),
            portcullis_url: portcullis::DEFAULT_URL.to_string(),
            portcullis_timeout: Duration::from_mins(2),
            max_message_length: 400,
            max_description_length: 200,
        }
    }
}

/// Titles plugin.
///
/// Fetches pages posted as URLs in a channel and posts their title and OpenGraph metadata once
/// the document head has been tokenized.
///
/// Pages are fetched through the local portcullis sidecar, which presents the measured Firefox
/// transport and runs the challenge scripts of bot-protected sites.
pub struct Titles {
    /// The sidecar client used for fetching pages.
    portcullis: portcullis::Client,
    /// The plugin settings used when processing URLs.
    ///
    /// Shared rather than cloned per URL: posted URLs are frequent and the settings carry the
    /// configured `ignored_hosts`.
    settings: Arc<Settings>,
    /// The catalog of registered plugins, cached on load or on first use.
    ///
    /// The catalog is published once, before any plugin task starts, so the handle stays valid
    /// for the process lifetime. Once a handle is cached, a replacement published later is not
    /// observed. The catalog indexes the exact hosts that other plugins handle, so the per-URL
    /// check does not walk every entry.
    catalog: OnceLock<Arc<PluginCatalog>>,
    /// Bounds how many fetches are in flight at once.
    ///
    /// Shared rather than cloned per URL: the permits are the plugin's concurrency budget.
    fetches: Arc<Semaphore>,
}

// Manual implementation: the sidecar client is opaque, so it is summarized by the settings, the
// cached catalog size, and the remaining fetch permits.
impl fmt::Debug for Titles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Titles")
            .field("settings", &self.settings)
            .field("portcullis", &self.portcullis)
            .field(
                "catalog_entries",
                &self
                    .catalog
                    .get()
                    .map_or(0, |catalog| catalog.entries.len()),
            )
            .field("fetches_available", &self.fetches.available_permits())
            .finish_non_exhaustive()
    }
}

#[plugin(name = "titles", settings = Settings, urls(any))]
impl Titles {
    fn new(ctx: &Context, settings: &Settings) -> Result<Self, ZetaError> {
        let endpoint = portcullis::endpoint_url(&settings.portcullis_url).map_err(plugin_err)?;
        let portcullis =
            portcullis::Client::new(ctx.http().clone(), settings.portcullis_timeout, endpoint);

        Ok(Self {
            portcullis,
            settings: Arc::new(settings.clone()),
            catalog: OnceLock::new(),
            fetches: Arc::new(Semaphore::new(FETCH_CONCURRENCY)),
        })
    }

    #[handler(loaded)]
    async fn loaded(&mut self, ctx: &Context, _client: &Client) -> Result<(), ZetaError> {
        if let Some(catalog) = ctx.shared().get::<PluginCatalog>() {
            self.cache_catalog(catalog);
        }

        Ok(())
    }

    #[handler(url)]
    async fn handle_url(
        &self,
        ctx: &Context,
        client: &Client,
        event: &UrlEvent,
    ) -> Result<(), ZetaError> {
        if should_ignore(event.text()) {
            return Ok(());
        }

        let url = event.url();

        if let Some(scheme) = event.repaired_from {
            debug!(url.scheme = %scheme, url.full = %RedactedUrlRef::from_url(url), "posting repaired url");

            if let Err(error) = send_reply(client, event.channel(), plain_reply(url)) {
                warn!(exception.message = %error, "could not send repaired url");
            }
        }

        // The checks run on the borrowed URL, before the `Arc` clones needed by the spawned task.
        let catalog = self.catalog(ctx);

        if is_ignored_host(url, &self.settings.ignored_hosts) || is_catalog_handled(url, catalog) {
            debug!(
                url.full = %RedactedUrlRef::from_url(url),
                "skipping url handled by another plugin"
            );

            return Ok(());
        }

        if is_binary_url(url) {
            debug!(
                url.full = %RedactedUrlRef::from_url(url),
                "skipping url that looks like binary content"
            );

            return Ok(());
        }

        self.process_url(event.url_arc(), event.channel(), client)
            .await;

        Ok(())
    }
}
