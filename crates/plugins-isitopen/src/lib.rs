//! Answers Danish natural-language questions about a place's opening hours.
//!
//! Messages addressed to the bot that match one of the question patterns —
//! `hvornår åbner X?`, `hvad tid lukker X?`, `er X åbent?`, `er X lukket?` — are looked up
//! through the Google Maps Places API (a text search followed by a place details call) and
//! answered in Danish: the opening or closing time of the queried weekday, whether the place
//! is currently open, 24/7 detection, or a status message when the place has no recorded
//! opening hours.
//!
//! The Google Maps API key is set in `[plugins.isitopen]`, falling back to the
//! `GOOGLE_MAPS_API_KEY` environment variable; a missing key fails plugin initialization and
//! the plugin is skipped at startup.

use std::fmt;

use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, Time};
use tracing::debug;

use zeta_http as http;
use zeta_http::reqwest;
use zeta_plugin::irc;
use zeta_plugin::irc::{BOLD, plain_reply, send_reply};
use zeta_plugin::{Chain, Client, Context, MessageEvent, ZetaError, plugin, resolve_secret};
use zeta_utils::text;

mod model;
mod places;

use self::model::{PlaceDetails, format_time};

/// Settings for the isitopen plugin, from its `[plugins.isitopen]` configuration section.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    /// The Google Maps API key.
    ///
    /// Falls back to the `GOOGLE_MAPS_API_KEY` environment variable when unset.
    pub api_key: Option<String>,
}

/// Plugin that allows users to query opening hours for places using the Google Maps API.
///
/// It supports natural language queries in Danish, such as "hvornår åbner X?" or "er X åben?".
pub struct IsItOpen {
    client: reqwest::Client,
    api_key: String,
}

// Manual implementation: the API key and the opaque HTTP client are not printed.
impl fmt::Debug for IsItOpen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IsItOpen").finish_non_exhaustive()
    }
}

/// Errors that can occur during plugin execution.
#[derive(thiserror::Error, Debug)]
pub enum Error {
    /// The request failed, or the API response was unusable.
    #[error("the places request failed")]
    Api(#[from] http::ApiError),
    /// No matching place was found, or the place has no opening hours.
    #[error("place not found")]
    NotFound,
    /// The Google Maps API returned an error status.
    #[error("the places api returned an error")]
    Places,
}

#[plugin(name = "isitopen", settings = Settings, messages)]
impl IsItOpen {
    fn new(ctx: &Context, settings: &Settings) -> Result<Self, ZetaError> {
        let api_key = resolve_secret(settings.api_key.as_deref(), "GOOGLE_MAPS_API_KEY")?;
        let client = ctx.http().clone();

        Ok(Self { client, api_key })
    }

    #[handler(message)]
    async fn handle_message(
        &self,
        _ctx: &Context,
        client: &Client,
        event: &MessageEvent,
    ) -> Result<(), ZetaError> {
        let current_nickname = client.current_nickname();

        // Check if the message is addressed to the bot
        if let Some(msg) = irc::strip_nick_prefix(event.text(), current_nickname)
            && let Some(nick) = event.sender().map(|sender| sender.nick)
        {
            self.process_query(event.channel(), nick, msg, client)
                .await?;
        }

        Ok(())
    }
}

impl IsItOpen {
    /// Determines the type of query and processes it.
    async fn process_query(
        &self,
        channel: &str,
        nick: &str,
        query: &str,
        client: &Client,
    ) -> Result<(), ZetaError> {
        let Some((action, place_name)) = parse_query(query) else {
            return Ok(());
        };

        let message = match self.find_place(place_name).await {
            Ok(place) => match action {
                QueryAction::OpeningTime => Self::format_opening_time(&place, nick),
                QueryAction::ClosingTime => Self::format_closing_time(&place, nick),
                QueryAction::IsOpen => Self::format_is_open(&place, nick),
                QueryAction::IsClosed => Self::format_is_closed(&place, nick),
            },
            Err(error) => {
                // `zeta-http` already logs a failed request; only the lookup context is missing.
                if matches!(error, Error::Api(_)) {
                    debug!(exception.message = %Chain(&error), "isitopen lookup failed");
                }

                plain_reply(lookup_reply(&error))
            }
        };

        send_reply(client, channel, message)?;

        Ok(())
    }

    fn format_opening_time(place: &PlaceDetails, nick: &str) -> String {
        let name = &place.name;
        let now = place.local_now();

        match opening_state(place) {
            OpeningState::AlwaysOpen => always_open_reply(nick, name, ""),
            OpeningState::OpenNow => place.opening_time(now).map_or_else(
                || format!("{nick}: {BOLD}{name}{BOLD} har allerede åbent"),
                |opening_time| {
                    format!(
                        "{nick}: {BOLD}{name}{BOLD} har allerede åbent - de åbnede kl. {BOLD}{opening_time}{BOLD}"
                    )
                },
            ),
            OpeningState::Closed => place.opening_time(now).map_or_else(
                || format!("{nick}: pas - {BOLD}{name}{BOLD} har ikke nogen åbningstid"),
                |opening_time| {
                    format!("{nick}: {BOLD}{name}{BOLD} åbner kl. {BOLD}{opening_time}{BOLD}")
                },
            ),
        }
    }

    fn format_closing_time(place: &PlaceDetails, nick: &str) -> String {
        let name = &place.name;
        let now = place.local_now();

        match opening_state(place) {
            OpeningState::AlwaysOpen => always_open_reply(nick, name, ""),
            OpeningState::OpenNow => {
                let closing = place.closing_time_or_unknown(now);
                let opening = place.opening_time_or_unknown(now);
                format!(
                    "{nick}: {BOLD}{name}{BOLD} lukker kl. {BOLD}{closing}{BOLD} - de åbnede kl. {BOLD}{opening}{BOLD}"
                )
            }
            OpeningState::Closed => {
                let (open_time, close_time) = place.open_and_close_time(now);

                if let (Some(open), Some(close)) = (open_time, close_time) {
                    let closing_str = format_time(close);

                    opening_later_today(open, now).map_or_else(
                        || format!("{nick}: {BOLD}{name}{BOLD} har lukket for resten af dagen"),
                        |opening_str| {
                            format!(
                                "{nick}: {BOLD}{name}{BOLD} lukker kl. {BOLD}{closing_str}{BOLD}, men de har ikke åbent endnu - de åbner først kl. {BOLD}{opening_str}{BOLD}"
                            )
                        },
                    )
                } else {
                    format!("{nick}: pas - {BOLD}{name}{BOLD} har ikke nogen lukketid")
                }
            }
        }
    }

    fn format_is_open(place: &PlaceDetails, nick: &str) -> String {
        let name = &place.name;
        let now = place.local_now();

        match opening_state(place) {
            OpeningState::AlwaysOpen => always_open_reply(nick, name, "ja, "),
            OpeningState::OpenNow => {
                let opening = place.opening_time_or_unknown(now);
                format!("{nick}: ja, {BOLD}{name}{BOLD} åbnede kl. {BOLD}{opening}{BOLD} i dag")
            }
            OpeningState::Closed => {
                let (open_time, close_time) = place.open_and_close_time(now);

                if let (Some(open), Some(_close)) = (open_time, close_time) {
                    opening_later_today(open, now).map_or_else(
                        || format!("{nick}: nej, {BOLD}{name}{BOLD} har lukket for i dag"),
                        |opening_str| {
                            format!(
                                "{nick}: nej, {BOLD}{name}{BOLD} har lukket, men de åbner kl. {BOLD}{opening_str}{BOLD}"
                            )
                        },
                    )
                } else {
                    format!("{nick}: pas - {BOLD}{name}{BOLD} har ikke nogen åben- og lukketid")
                }
            }
        }
    }

    fn format_is_closed(place: &PlaceDetails, nick: &str) -> String {
        let name = &place.name;
        let now = place.local_now();

        match opening_state(place) {
            OpeningState::AlwaysOpen => always_open_reply(nick, name, "nej, "),
            OpeningState::OpenNow => {
                let opening = place.opening_time_or_unknown(now);
                let closing = place.closing_time_or_unknown(now);
                format!(
                    "{nick}: nej, {BOLD}{name}{BOLD} åbnede kl. {BOLD}{opening}{BOLD} og lukker kl. {BOLD}{closing}{BOLD} i dag"
                )
            }
            OpeningState::Closed => {
                let (open_time, _close_time) = place.open_and_close_time(now);

                if let Some(open) = open_time
                    && let Some(opening_str) = opening_later_today(open, now)
                {
                    format!(
                        "{nick}: ja, {BOLD}{name}{BOLD} har lukket, men de åbner kl. {BOLD}{opening_str}{BOLD}"
                    )
                } else {
                    format!("{nick}: ja, {BOLD}{name}{BOLD} har lukket for i dag")
                }
            }
        }
    }
}

/// The opening state the formatters branch on, in priority order.
#[derive(Clone, Copy, Debug)]
enum OpeningState {
    AlwaysOpen,
    OpenNow,
    Closed,
}

/// Classifies `place` as always open, open now, or closed.
fn opening_state(place: &PlaceDetails) -> OpeningState {
    if place.is_always_open() {
        OpeningState::AlwaysOpen
    } else if place.is_open_now() {
        OpeningState::OpenNow
    } else {
        OpeningState::Closed
    }
}

/// Returns the formatted opening time when `open` has not passed yet today.
fn opening_later_today(open: Time, now: OffsetDateTime) -> Option<String> {
    (open >= now.time()).then(|| format_time(open))
}

/// Formats the always-open reply with `verdict` between the nick and the place name.
fn always_open_reply(nick: &str, name: &str, verdict: &str) -> String {
    format!("{nick}: {verdict}{BOLD}{name}{BOLD} har døgnåbent")
}

/// Formats a failed place lookup.
fn lookup_reply(error: &Error) -> String {
    const CONTEXT: &str = "could not look up the place";

    match error {
        Error::NotFound => format!("{CONTEXT}: {error}"),
        Error::Api(_) | Error::Places => CONTEXT.to_owned(),
    }
}

/// Parses a Danish natural-language question about a place's opening hours.
fn parse_query(query: &str) -> Option<(QueryAction, &str)> {
    let query = query.strip_suffix('?')?;

    for prefix in ["hvornår åbner ", "hvad tid åbner "] {
        if let Some(place) = text::strip_prefix_ignore_case(query, prefix) {
            return Some((QueryAction::OpeningTime, place));
        }
    }

    for prefix in ["hvornår lukker ", "hvad tid lukker "] {
        if let Some(place) = text::strip_prefix_ignore_case(query, prefix) {
            return Some((QueryAction::ClosingTime, place));
        }
    }

    for prefix in ["har ", "er "] {
        if let Some(rest) = text::strip_prefix_ignore_case(query, prefix) {
            for suffix in [" åbent", " åben"] {
                if let Some(place) = text::strip_suffix_ignore_case(rest, suffix) {
                    return Some((QueryAction::IsOpen, place));
                }
            }

            if let Some(place) = text::strip_suffix_ignore_case(rest, " lukket") {
                return Some((QueryAction::IsClosed, place));
            }
        }
    }

    None
}

/// The question intent parsed from a message.
#[derive(Debug, PartialEq, Eq)]
enum QueryAction {
    OpeningTime,
    ClosingTime,
    IsOpen,
    IsClosed,
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeta_test_support::{api_error, settings_tests};

    settings_tests! {
        Settings,
        settings,
        default: {
            assert!(settings.api_key.is_none());
        }
        deserialize: {
            "api_key": "secret",
        } assert: {
            assert_eq!(settings.api_key.as_deref(), Some("secret"));
        }
    }

    #[test]
    fn formats_lookup_failures() {
        assert_eq!(
            lookup_reply(&Error::NotFound),
            "could not look up the place: place not found"
        );
        assert_eq!(lookup_reply(&Error::Places), "could not look up the place");

        let reply = lookup_reply(&api_error());

        assert_eq!(reply, "could not look up the place");
        assert!(!reply.contains("request"));
    }

    #[test]
    fn parses_danish_opening_hour_questions() {
        let cases = [
            (
                "hvornår åbner Netto?",
                Some((QueryAction::OpeningTime, "Netto")),
            ),
            (
                "HVAD TID ÅBNER Café?",
                Some((QueryAction::OpeningTime, "Café")),
            ),
            (
                "hvornår lukker Netto?",
                Some((QueryAction::ClosingTime, "Netto")),
            ),
            (
                "hvad tid lukker Netto?",
                Some((QueryAction::ClosingTime, "Netto")),
            ),
            ("har Netto åbent?", Some((QueryAction::IsOpen, "Netto"))),
            ("er Netto åben?", Some((QueryAction::IsOpen, "Netto"))),
            ("er Netto lukket?", Some((QueryAction::IsClosed, "Netto"))),
            ("er  åbent?", Some((QueryAction::IsOpen, ""))),
            ("er  lukket?", Some((QueryAction::IsClosed, ""))),
            (
                "hvornår åbner Netto??",
                Some((QueryAction::OpeningTime, "Netto?")),
            ),
        ];

        for (query, expected) in cases {
            assert_eq!(parse_query(query), expected, "{query}");
        }
    }

    #[test]
    fn rejects_unmatched_opening_hour_questions() {
        for query in [
            "hvornår åbner Netto",
            "hvornår åbner Netto? ",
            "er Netto åben",
            "hvor er Netto?",
            "",
            "?",
        ] {
            assert_eq!(parse_query(query), None, "{query}");
        }
    }
}
