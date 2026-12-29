//! Looks up TV shows in TVmaze and reports their next episode.
//!
//! The `.next <show>` command searches TVmaze for the show (single search, first match) and
//! replies with when its next episode airs — title, season and episode numbers, and the time
//! until the airstamp in words — or, when no next episode is scheduled, with the show's
//! current status ("Running", "Ended"). An unknown show, a failed request, and other errors
//! are reported in the channel.
//!
//! The TVmaze API is public and needs no credentials. The plugin has no settings.
use serde::Deserialize;
use tracing::{debug, instrument};

use zeta_http as http;
use zeta_http::reqwest::Url;
use zeta_plugin::irc;
use zeta_plugin::irc::{
    RESET, emphasized, labeled_reply, labeled_reply_with_subject, send_lookup_reply,
};
use zeta_plugin::{Client, CommandEvent, Context, ZetaError, plugin};
use zeta_url::RedactedUrl;
use zeta_utils::duration::DistanceInWordsExt;

/// The single-search endpoint shows are looked up against.
const SINGLESEARCH_URL: &str = "https://api.tvmaze.com/singlesearch/shows";

/// Errors that can occur while talking to the TVmaze API.
#[derive(thiserror::Error, Debug)]
pub enum Error {
    /// The request to TVmaze failed, or its response could not be handled.
    ///
    /// `Display` is reply-grade; the underlying failure stays in the source chain.
    #[error("the tvmaze request failed")]
    Api(#[from] http::ApiError),
    /// No show matches the search query.
    #[error("resource not found")]
    NotFound,
}

/// The TVmaze plugin: looks up shows and their next episodes.
#[derive(Debug)]
pub struct Tvmaze {
    /// HTTP client for API requests.
    client: http::HttpClient,
}

/// Represents a TV show from the TVmaze API.
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Show {
    /// Unique TVmaze identifier for the show.
    id: u64,
    /// URL to the show's details page.
    url: String,
    /// Name of the show.
    name: String,
    /// Type of show (e.g., "Scripted")
    #[serde(rename = "type")]
    #[allow(clippy::struct_field_names)]
    show_type: Option<String>,
    /// Primary language of the show.
    language: Option<String>,
    /// List of genres associated with the show.
    genres: Vec<String>,
    /// Current status of the show (e.g., "Running", "Ended").
    status: String,
    /// Runtime of episodes in minutes.
    runtime: Option<u64>,
    /// Average runtime of episodes in minutes.
    average_runtime: Option<u64>,
    /// Date when the show premiered.
    premiered: Option<String>,
    /// Date when the show ended.
    ended: Option<String>,
    /// URL to an official website.
    official_site: Option<String>,
    /// External service identifiers.
    externals: Option<Externals>,
    /// Embedded response data.
    #[serde(rename = "_embedded")]
    embedded: Option<Embedded>,
}

/// External service identifiers for a show.
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
pub struct Externals {
    /// TVRage resource ID, if available.
    tvrage: Option<u64>,
    /// TheTVDB resource ID, if available.
    thetvdb: Option<u64>,
    /// IMDb resource ID, if available.
    imdb: Option<String>,
}

/// Embedded data in API responses.
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
pub struct Embedded {
    /// Next episode information, if available.
    #[serde(rename = "nextepisode")]
    next_episode: Option<Episode>,
    /// List of episodes, if available.
    episodes: Option<Vec<Episode>>,
}

/// Represents an episode from the TVmaze API.
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
pub struct Episode {
    /// Unique TVmaze identifier for the episode.
    pub id: u64,
    /// Name of the episode.
    pub name: String,
    /// Season number.
    pub season: u64,
    /// Episode number within the season.
    pub number: u64,
    /// Timestamp when the episode airs.
    #[serde(with = "time::serde::rfc3339::option")]
    pub airstamp: Option<time::OffsetDateTime>,
}

#[plugin(name = "tvmaze")]
impl Tvmaze {
    // The `Plugin` trait requires the constructor to return `Result`, even when initialization
    // cannot fail.
    fn new(ctx: &Context) -> Result<Self, ZetaError> {
        Ok(Self {
            client: ctx.http().clone().into(),
        })
    }

    /// Replies to `.next` with the show's next episode, or its current status.
    #[command(
        ".next",
        "Show when a show's next episode airs",
        event,
        usage_hint = "<show>"
    )]
    async fn next(
        &self,
        _ctx: &Context,
        client: &Client,
        command: &CommandEvent,
    ) -> Result<(), ZetaError> {
        send_lookup_reply(
            client,
            command.channel(),
            self.single_search(command.args()),
            |show| Self::format_show_message(&show),
            |error| {
                zeta_plugin::log_lookup_failure!(error, true, "tvmaze lookup failed");

                Self::format_error_message(&error)
            },
        )
        .await?;

        Ok(())
    }
}

impl Tvmaze {
    /// Searches for a single show using the TVmaze API.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the show to search for
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] if no show matches the search query, and an
    /// [`Error::Api`] if the request fails or the response cannot be handled.
    #[instrument(name = "tvmaze.search", skip_all, fields(search.query = %name))]
    pub async fn single_search(&self, name: &str) -> Result<Show, Error> {
        let url = Self::build_search_url(name);
        debug!(
            url.full = %RedactedUrl::from_url(&url),
            "requesting single search"
        );

        let show = http::get_json_or_404(self.client.get(url), Error::NotFound).await?;

        debug!(?show, "finished parsing show");

        Ok(show)
    }

    /// Formats a show message based on whether there's a next episode.
    fn format_show_message(show: &Show) -> String {
        show.embedded
            .as_ref()
            .and_then(|e| e.next_episode.as_ref())
            .map_or_else(
                || Self::format_show_status_message(show),
                |episode| Self::format_next_episode_message(show, episode),
            )
    }

    /// Formats a message about the next episode.
    fn format_next_episode_message(show: &Show, episode: &Episode) -> String {
        let title = irc::unstyle_text(&episode.name);
        let season = episode.season;
        let number = episode.number;
        let time_until_air = episode
            .airstamp
            .map_or_else(|| "???".to_string(), DistanceInWordsExt::time_until);
        let content = format!(
            "Next episode “{}” ({}) airs in{RESET} {time_until_air}",
            emphasized(&title),
            emphasized(format_args!("{season}x{number:02}"))
        );
        let name = irc::unstyle_text(&show.name);

        Self::build_formatted_message(Some(&name), &content)
    }

    /// Formats a message about the show's current status.
    fn format_show_status_message(show: &Show) -> String {
        let name = irc::unstyle_text(&show.name);
        let status = irc::unstyle_text(&show.status);
        let content = format!(
            "{} is currently marked as{} and there is no next episode",
            emphasized(&name),
            emphasized(format_args!(" {status}"))
        );

        Self::build_formatted_message(None, &content)
    }

    /// Formats an error message for display.
    fn format_error_message(error: &Error) -> String {
        let content = match error {
            Error::NotFound => "show not found",
            Error::Api(_) => "could not fetch show information",
        };

        Self::build_formatted_message(None, content)
    }

    /// Builds the search URL with query parameters.
    fn build_search_url(query: &str) -> Url {
        let mut url = Url::parse(SINGLESEARCH_URL).expect("single search url");

        url.query_pairs_mut()
            .append_pair("q", query)
            .append_pair("embed", "nextepisode");
        url
    }

    /// Formats a message for display in IRC with an optional subject name.
    fn build_formatted_message(subject: Option<&str>, message: &str) -> String {
        subject.map_or_else(
            || labeled_reply("TVmaze", message),
            |subject| labeled_reply_with_subject("TVmaze", subject, message),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use similar_asserts::assert_eq;
    use zeta_test_support::{assert_reply_grade, status_error};

    /// Decodes a recorded search response for a running show with a scheduled next episode.
    fn show_with_next_episode() -> Show {
        serde_json::from_str(
            r#"{
                "id": 123,
                "url": "https://www.tvmaze.com/shows/123/a-show",
                "name": "A Show",
                "type": "Scripted",
                "language": "English",
                "genres": ["Drama"],
                "status": "Running",
                "runtime": 60,
                "averageRuntime": 55,
                "premiered": "2020-01-01",
                "ended": null,
                "officialSite": null,
                "externals": {"tvrage": null, "thetvdb": 123, "imdb": "tt123"},
                "_embedded": {
                    "nextepisode": {
                        "id": 456,
                        "name": "The Next One",
                        "season": 2,
                        "number": 7,
                        "airstamp": "2020-06-01T20:00:00.000Z"
                    }
                }
            }"#,
        )
        .expect("the api response should decode")
    }

    #[test]
    fn formats_lookup_failures() {
        let not_found = irc::strip_formatting(&Tvmaze::format_error_message(&Error::NotFound));
        assert_eq!(not_found, "> TVmaze: show not found");

        let api = irc::strip_formatting(&Tvmaze::format_error_message(&status_error::<Error>()));
        assert_eq!(api, "> TVmaze: could not fetch show information");
        assert!(!api.contains("secret body"), "{api}");
    }

    #[test]
    fn api_failures_display_a_reply_grade_sentence() {
        let error = status_error::<Error>();

        assert_reply_grade(&error, "the tvmaze request failed", "secret body");
    }

    #[test]
    fn builds_the_search_url() {
        let url = Tvmaze::build_search_url("a show");

        // `query_pairs_mut` percent-encodes the space as `+`.
        assert_eq!(
            url.as_str(),
            "https://api.tvmaze.com/singlesearch/shows?q=a+show&embed=nextepisode"
        );
    }

    #[test]
    fn decodes_camel_case_fields_and_embedded_episodes() {
        let show = show_with_next_episode();

        assert_eq!(show.name, "A Show");
        assert_eq!(show.status, "Running");
        // The camelCase fields decode.
        assert_eq!(show.average_runtime, Some(55));
        assert_eq!(show.official_site, None);

        let episode = show
            .embedded
            .expect("the embedded payload should be present")
            .next_episode
            .expect("the next episode should be present");

        assert_eq!(episode.name, "The Next One");
        assert_eq!(episode.season, 2);
        assert_eq!(episode.number, 7);
        // The RFC 3339 airstamp decodes.
        assert!(episode.airstamp.is_some());
    }

    #[test]
    fn formats_the_next_episode_message() {
        use zeta_plugin::irc::{BOLD, COLOR, REPLY_MARKER};

        let show = show_with_next_episode();

        // The fixture's airstamp is in the past, so the time-until-air clamps to zero minutes.
        let raw = Tvmaze::format_show_message(&show);

        // The opens reset to the default color before the emphasized values; the trailing
        // `airs in` reset is open-ended and must not be followed by a color code.
        assert_eq!(
            raw,
            format!(
                "{REPLY_MARKER}{RESET}{BOLD} TVmaze{BOLD}{COLOR} ({RESET}A Show{COLOR}): \
                 Next episode “{RESET}The Next One{COLOR}” ({RESET}2x07{COLOR}) \
                 airs in{RESET} 0 minutes"
            )
        );
        assert!(raw.ends_with("airs in\x0f 0 minutes"), "{raw:?}");
        assert!(!raw.ends_with("\x0310"), "{raw:?}");

        let message = irc::strip_formatting(&raw);
        assert!(
            message.contains("Next episode “The Next One” (2x07) airs in 0 minutes"),
            "{message}"
        );
        // The show name prefixes the message as the reply subject.
        assert!(message.starts_with("> TVmaze (A Show): "), "{message}");
    }

    #[test]
    fn formats_the_status_message_without_a_next_episode() {
        use zeta_plugin::irc::{BOLD, COLOR, REPLY_MARKER};

        let mut show = show_with_next_episode();
        show.embedded = None;

        let raw = Tvmaze::format_show_message(&show);

        assert_eq!(
            raw,
            format!(
                "{REPLY_MARKER}{RESET}{BOLD} TVmaze:{BOLD}{COLOR} {RESET}A Show{COLOR} \
                 is currently marked as{RESET} Running{COLOR} and there is no next episode"
            )
        );
        assert!(
            raw.contains("marked as\x0f Running\x0310 and there is no next episode"),
            "{raw:?}"
        );

        let message = irc::strip_formatting(&raw);
        assert!(
            message.contains("A Show is currently marked as Running and there is no next episode"),
            "{message}"
        );
    }
}
