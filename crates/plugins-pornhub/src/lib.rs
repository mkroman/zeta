//! Expands PornHub links with video details.
//!
//! `view_video.php?viewkey=<id>` links on `www.pornhub.com` are looked up through the legacy
//! webmasters API and replied to with the video title and view count. A missing video maps to
//! a not-found error; every other lookup failure is logged and leaves the link unexpanded.
//!
//! The plugin has no settings.

use serde::Deserialize;
use tracing::{debug, warn};
use url::Url;

use zeta_http as http;
use zeta_plugin::irc;
use zeta_plugin::irc::{emphasized, plain_reply, send_reply};
use zeta_plugin::{Client, Context, UrlEvent, ZetaError, plugin};
use zeta_utils::text::{format_number, pluralize_noun};

/// The hostname for PornHub URLs.
const PORNHUB_HOST: &str = "www.pornhub.com";
/// The error code returned by the API when a video is not found.
const ERROR_CODE_NOT_FOUND: &str = "1002";

/// Plugin for handling PornHub video URLs and fetching video metadata.
#[derive(Debug)]
pub struct PornHub {
    /// The inner HTTP client.
    client: http::HttpClient,
}

/// Errors that can occur when interacting with the PornHub API.
#[derive(thiserror::Error, Debug)]
pub enum Error {
    /// The request to PornHub failed, or its response could not be handled.
    ///
    /// `Display` is reply-grade; the underlying failure stays in the source chain.
    #[error("the pornhub request failed")]
    Api(#[from] http::ApiError),
    /// The requested video does not exist.
    #[error("resource not found")]
    NotFound,
    /// The API returned an error other than a missing video.
    #[error("invalid response")]
    InvalidResponse,
}

/// Response from the PornHub API, either containing video data or an error.
#[derive(Deserialize, Debug)]
#[serde(untagged)]
#[allow(dead_code)]
enum ApiResponse {
    /// API error response with error details.
    Error {
        code: String,
        message: Option<String>,
        example: Option<String>,
    },
    /// Successful response containing video information.
    Video {
        /// Contains all the details about the video.
        video: Box<Video>,
    },
}

/// Represents the main video object with all its metadata.
#[derive(Deserialize, Debug)]
#[allow(clippy::struct_field_names, dead_code)]
pub struct Video {
    /// The duration of the video in "MM:SS" or "HH:MM:SS" format.
    pub duration: String,
    /// The total number of views.
    pub views: u64,
    /// The unique identifier for the video.
    pub video_id: String,
    /// The rating percentage (e.g., 92.3872).
    pub rating: f64,
    /// The total number of ratings submitted.
    pub ratings: u64,
    /// The title of the video.
    pub title: String,
    /// The URL to the video page.
    pub url: String,
    /// The URL of the default thumbnail image.
    pub default_thumb: String,
    /// The URL of the primary thumbnail image.
    pub thumb: String,
    /// The publication date and time in "YYYY-MM-DD HH:MM:SS" format.
    pub publish_date: String,
    /// A list of available thumbnail images.
    pub thumbs: Vec<Thumb>,
    /// A list of tags associated with the video.
    pub tags: Vec<Tag>,
    /// A list of pornstars featured in the video. Can be empty.
    pub pornstars: Vec<Pornstar>,
    /// A list of categories the video belongs to.
    pub categories: Vec<Category>,
    /// The segment or market (e.g., "straight").
    pub segment: String,
}

/// Represents a single thumbnail image with its properties.
#[derive(Deserialize, Debug)]
#[allow(dead_code)]
pub struct Thumb {
    /// The size of the thumbnail in "`WIDTHxHEIGHT`" format.
    pub size: String,
    /// The width of the thumbnail in pixels, as a string.
    pub width: String,
    /// The height of the thumbnail in pixels, as a string.
    pub height: String,
    /// The source URL of the thumbnail image.
    pub src: String,
}

/// Represents a tag associated with the video.
#[derive(Deserialize, Debug)]
#[allow(dead_code)]
pub struct Tag {
    /// The name of the tag.
    pub tag_name: String,
}

/// Represents a pornstar featured in the video.
#[derive(Deserialize, Debug)]
#[allow(dead_code)]
pub struct Pornstar {
    /// The name of the pornstar.
    pub pornstar_name: String,
}

/// Represents a category the video is classified under.
#[derive(Deserialize, Debug)]
#[allow(dead_code)]
pub struct Category {
    /// The name of the category.
    pub category: String,
}

#[plugin(name = "pornhub", urls(hosts = &[PORNHUB_HOST]))]
impl PornHub {
    /// Creates a new instance of the PornHub plugin.
    fn new(ctx: &Context) -> Result<Self, ZetaError> {
        Ok(Self {
            client: ctx.http().clone().into(),
        })
    }

    /// Processes incoming PornHub URLs.
    #[handler(url)]
    async fn handle_url(
        &self,
        _ctx: &Context,
        client: &Client,
        url: &UrlEvent,
    ) -> Result<(), ZetaError> {
        if let Err(error) = self.process_url(url.url(), url.channel(), client).await {
            zeta_plugin::log_lookup_failure!(
                error,
                matches!(error, Error::NotFound | Error::Api(_)),
                "could not process url"
            );
        }

        Ok(())
    }
}

impl PornHub {
    // Processes a single URL if it's a valid PornHub video URL.
    async fn process_url(&self, url: &Url, channel: &str, client: &Client) -> Result<(), Error> {
        if is_pornhub_video_url(url)
            && let Some(video_id) = zeta_url::query_param(url, "viewkey")
        {
            debug!(media.id = %video_id, "processing video");
            let video = self.video_by_id(&video_id).await?;
            debug!(?video, "fetched video");

            if let Err(error) = send_reply(client, channel, Self::format_video_message(&video)) {
                warn!(exception.message = %error, "could not send the pornhub summary");
            }
        }

        Ok(())
    }

    /// Fetches video information by its ID from the PornHub API.
    ///
    async fn video_by_id(&self, video_id: &str) -> Result<Video, Error> {
        let url = Url::parse_with_params(
            "https://www.pornhub.com/webmasters/video_by_id",
            [("id", video_id)],
        )
        .map_err(|_| Error::InvalidResponse)?;

        let json: ApiResponse = http::get_json(self.client.get(url)).await?;

        match json {
            ApiResponse::Error { code, .. } => {
                if code == ERROR_CODE_NOT_FOUND {
                    Err(Error::NotFound)
                } else {
                    Err(Error::InvalidResponse)
                }
            }
            ApiResponse::Video { video } => Ok(*video),
        }
    }

    /// Formats a message about the video.
    fn format_video_message(video: &Video) -> String {
        let views = format_number(video.views);
        let view_noun = pluralize_noun(video.views, "view");

        plain_reply(format_args!(
            "“{}” is a PornHub video with{} {view_noun}",
            emphasized(irc::unstyle_text(&video.title)),
            emphasized(format_args!(" {views}"))
        ))
    }
}

/// Checks if the URL is a valid PornHub video URL.
///
/// The dispatcher only delivers URLs whose host matches the plugin's registered host, so only
/// the path is checked here.
#[must_use]
pub fn is_pornhub_video_url(url: &Url) -> bool {
    url.path() == "/view_video.php"
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeta_test_support::{assert_reply_grade, status_error};

    #[test]
    fn api_failures_display_a_reply_grade_sentence() {
        let error = status_error::<Error>();

        assert_reply_grade(&error, "the pornhub request failed", "secret body");
    }
}
