//! Client for the Reddit API.

use std::sync::Arc;
use std::time::Duration;

use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use secrecy::SecretString;
use serde_json::Error as JsonError;
use serde_path_to_error::Error as ErrorWithSerdePath;
use tracing::{debug, instrument, trace};
use url::Url;
use zeta_http::json;
use zeta_http::oauth::Credentials;
use zeta_http::{ApiError, RedirectError, redirect_location};
use zeta_url::RedactedUrl;

use crate::urls::{classify_reddit_url, is_id, is_image_path, is_subreddit, is_username};
use crate::{
    BASE_URL, Error, HTTP_TIMEOUT, Item, Link, OAUTH_BASE_URL, Submission, Subreddit, TOKEN_URL,
    USER_AGENT,
};

/// Reddit client.
#[derive(Debug)]
pub struct Client {
    /// The client-credentials API client, holding the shared HTTP client and cached token.
    credentials: Credentials,
}

/// Options for building a Reddit [`Client`].
///
/// Unset options keep the crate's defaults: [`USER_AGENT`](crate::USER_AGENT) for the user agent
/// and [`HTTP_TIMEOUT`](crate::HTTP_TIMEOUT) for the timeout.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct ClientOptions {
    /// The HTTP user agent sent with every request.
    ///
    /// Defaults to [`USER_AGENT`](crate::USER_AGENT) when unset.
    pub user_agent: Option<String>,
    /// The duration before a HTTP request times out.
    ///
    /// Defaults to [`HTTP_TIMEOUT`](crate::HTTP_TIMEOUT) when unset.
    pub timeout: Option<Duration>,
}

impl Client {
    /// Constructs a new [`Client`] for interacting with the Reddit API using the default
    /// [`ClientOptions`].
    ///
    /// # Examples
    ///
    /// ```
    /// # fn example() -> Result<(), reddit::Error> {
    /// let client_id = "reddit client id";
    /// let client_secret = "reddit client secret";
    /// let client = reddit::Client::try_new(client_id, client_secret)?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`Error::BuildClient`] if the HTTP client fails to build.
    pub fn try_new(
        client_id: impl Into<String>,
        client_secret: impl Into<SecretString>,
    ) -> Result<Self, Error> {
        Self::try_new_with_options(client_id, client_secret, ClientOptions::default())
    }

    /// Constructs a new [`Client`] for interacting with the Reddit API using the given options.
    ///
    /// # Errors
    ///
    /// Returns [`Error::BuildClient`] if the HTTP client fails to build.
    pub fn try_new_with_options(
        client_id: impl Into<String>,
        client_secret: impl Into<SecretString>,
        options: ClientOptions,
    ) -> Result<Self, Error> {
        let client_id = client_id.into();
        let client_secret = client_secret.into();
        let user_agent = options.user_agent.unwrap_or_else(|| USER_AGENT.to_string());
        let http = zeta_http::try_build(zeta_http::client_builder(
            options.timeout.unwrap_or(HTTP_TIMEOUT),
            Some(&user_agent),
        ))
        .map_err(Error::BuildClient)?;

        debug!(reddit.client.id = %client_id, "using client id");

        let credentials = Credentials::new(http, TOKEN_URL, client_id, client_secret);

        Ok(Self { credentials })
    }

    /// Builds the token request for the Reddit client-credentials grant, authenticating the
    /// application with a Basic authorization header.
    fn token_grant(client: &reqwest::Client, credentials: &Credentials) -> reqwest::RequestBuilder {
        debug!("access token expired or missing, requesting new token");

        client
            .post(TOKEN_URL)
            .basic_auth(credentials.client_id(), Some(credentials.client_secret()))
            .body("grant_type=client_credentials")
    }

    /// Returns a valid access token, requesting a new one through the client-credentials grant
    /// when the cached token is missing or about to expire.
    #[instrument(name = "reddit.auth", skip_all)]
    async fn access_token(&self) -> Result<Arc<str>, Error> {
        self.credentials
            .access_token_shared(Self::token_grant)
            .await
            .map_err(Error::from)
    }

    /// Sends the request and parses its JSON body into an [`Item`].
    ///
    /// A `404` status returns `Ok(None)`; any other error status maps to [`Error::Http`].
    ///
    /// # Errors
    ///
    /// Returns an error if the request fails, the response is an error status other than `404`,
    /// or the body cannot be parsed.
    async fn send_json(
        &self,
        request: reqwest::RequestBuilder,
        on_parse: fn(ErrorWithSerdePath<JsonError>) -> Error,
    ) -> Result<Option<Item>, Error> {
        let response = zeta_http::send(request).await.map_err(Error::Reqwest)?;

        // A 404 is a miss, not a failure: classify it before reading the body so a truncated
        // error response cannot turn a missing submission into a request failure.
        if response.status() == StatusCode::NOT_FOUND {
            debug!("resource not found");

            return Ok(None);
        }

        let text = match zeta_http::parse_text(response).await {
            Ok(text) => text,
            Err(ApiError::Status { status, .. }) => return Err(Error::Http(status)),
            Err(ApiError::Request(error)) => return Err(Error::Reqwest(error)),
            // `parse_text` only returns `Status` or `Request`; `Deserialize` and any future
            // `ApiError` variant keep their source chain instead of collapsing to
            // `InvalidResponse` without detail.
            Err(error) => return Err(Error::UnexpectedResponse(error)),
        };

        trace!("response is ok, parsing response");

        let item = json::from_str(&text).map_err(on_parse)?;

        Ok(Some(item))
    }

    /// Builds an authenticated GET request for `path` on the OAuth API, with the bearer token and
    /// JSON content type set.
    ///
    /// # Errors
    ///
    /// Returns an error if the access token cannot be obtained.
    async fn authorized_get(&self, path: &str) -> Result<reqwest::RequestBuilder, Error> {
        let access_token = self.access_token().await?;

        Ok(self
            .credentials
            .client()
            .get(format!("{OAUTH_BASE_URL}{path}"))
            .header(AUTHORIZATION, format!("bearer {access_token}"))
            .header(CONTENT_TYPE, "application/json"))
    }

    /// Fetches and returns details about a given submission.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidId`] if `article` is not a valid Reddit id, and otherwise an error
    /// if the access token cannot be obtained, the request fails, the submission does not exist,
    /// or the response cannot be parsed as a submission.
    #[instrument(name = "reddit.submission", skip_all, fields(reddit.submission.id = %article))]
    pub async fn submission(&self, article: &str) -> Result<Submission, Error> {
        let path = submission_path(article)?;

        debug!("requesting submission");

        let request = self.authorized_get(&path).await?;
        let item = self
            .send_json(request, Error::DeserializeSubmission)
            .await?
            .ok_or(Error::SubmissionNotFound)?;

        select_submission(item)?.ok_or(Error::InvalidResponse)
    }

    /// Fetches and returns details about a given video submission.
    ///
    /// The submission is looked up by its canonical `https://v.redd.it/…` URL through the API.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidId`] if `id` is not a valid Reddit id,
    /// [`Error::SubmissionNotFound`] if no submission has the video, or any error from the API
    /// request.
    #[instrument(name = "reddit.video", skip_all, fields(media.id = %id))]
    pub async fn video(&self, id: &str) -> Result<Submission, Error> {
        let url = video_url(id)?;

        debug!(url.full = %RedactedUrl::from_unparsed(&url), "requesting submission for video link");

        self.submission_by_url(&url).await
    }

    /// Fetches and returns details about the submission of a given i.redd.it image.
    ///
    /// The submission is looked up by its canonical `https://i.redd.it/…` URL through the API.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidImagePath`] if `path` is not a valid i.redd.it image path,
    /// [`Error::SubmissionNotFound`] if no submission has the image, or any error from the API
    /// request.
    #[instrument(name = "reddit.image", skip_all)]
    pub async fn image(&self, path: &str) -> Result<Submission, Error> {
        let url = image_url(path)?;

        debug!(url.full = %RedactedUrl::from_unparsed(&url), "requesting submission for image link");

        self.submission_by_url(&url).await
    }

    /// Looks up a submission by an exact outlink URL through the API.
    async fn submission_by_url(&self, url: &str) -> Result<Submission, Error> {
        let request = self
            .authorized_get("/api/info")
            .await?
            .query(&[("url", url)]);
        let item = self
            .send_json(request, Error::DeserializeSubmission)
            .await?
            .ok_or(Error::SubmissionNotFound)?;

        select_submission(item)?.ok_or(Error::SubmissionNotFound)
    }

    /// Fetches and returns details about the subreddit.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidSubreddit`] if `name` is not a valid subreddit name, and otherwise
    /// an error if the access token cannot be obtained, the request fails, the subreddit does
    /// not exist, or the response cannot be parsed as a subreddit.
    #[instrument(name = "reddit.subreddit", skip_all, fields(reddit.subreddit.name = %name))]
    pub async fn subreddit_about_info(&self, name: &str) -> Result<Subreddit, Error> {
        let path = subreddit_about_path(name)?;

        debug!("requesting subreddit details");

        let request = self.authorized_get(&path).await?;
        let item = self
            .send_json(request, Error::DeserializeSubreddit)
            .await?
            .ok_or(Error::SubredditNotFound)?;

        match item {
            Item::Subreddit(subreddit) => Ok(subreddit),
            _ => Err(Error::InvalidResponse),
        }
    }

    /// Resolves a shortened subreddit link (`/r/<subreddit>/s/<id>`) to the comment or
    /// submission link it redirects to.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidSubreddit`] if `subreddit` is not a valid subreddit name,
    /// [`Error::InvalidId`] if `id` is not a valid Reddit id, and otherwise an error if the
    /// request fails, the link does not redirect, or the redirect target is not a Reddit
    /// submission, comment, or gallery link.
    pub async fn resolve_shortened_link(&self, subreddit: &str, id: &str) -> Result<Link, Error> {
        let url = shortened_link_url(subreddit, id)?;

        debug!(
            reddit.subreddit.name = %subreddit,
            reddit.shortlink.id = %id,
            "requesting short link to find redirect location"
        );

        self.resolve_short_url(&url).await
    }

    /// Resolves a shortened user link (`/u/<username>/s/<id>` or `/user/<username>/s/<id>`) to
    /// the comment or submission link it redirects to.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidUsername`] if `username` is not a valid Reddit username,
    /// [`Error::InvalidId`] if `id` is not a valid Reddit id, and otherwise an error if the
    /// request fails, the link does not redirect, or the redirect target is not a Reddit
    /// submission, comment, or gallery link.
    pub async fn resolve_user_shortened_link(
        &self,
        username: &str,
        id: &str,
    ) -> Result<Link, Error> {
        let url = user_shortened_link_url(username, id)?;

        debug!(
            reddit.shortlink.id = %id,
            "requesting user short link to find redirect location"
        );

        self.resolve_short_url(&url).await
    }

    /// Follows a shortened link's redirect and classifies its target.
    async fn resolve_short_url(&self, url: &str) -> Result<Link, Error> {
        let location = redirect_location(self.credentials.client().head(url))
            .await
            .map_err(|error| match error {
                // `zeta_http::redirect_location` already logged the failed request at warn
                // level inside its span.
                RedirectError::Request(error) => Error::Reqwest(error),
                other => Error::InvalidRedirect(other),
            })?;

        classify_short_link_target(&location)
    }
}

/// Builds the API path for a submission, rejecting an id that is not a valid Reddit id.
///
/// The id is interpolated into an OAuth API path, so validating it before formatting keeps a
/// crafted value from adding path segments, a query string or a fragment to the request.
///
/// # Errors
///
/// Returns [`Error::InvalidId`] when `article` is not a valid Reddit id.
fn submission_path(article: &str) -> Result<String, Error> {
    if !is_id(article) {
        return Err(Error::InvalidId);
    }

    Ok(format!("/by_id/t3_{article}"))
}

/// Builds the canonical URL of a video submission, rejecting an id that is not a valid Reddit id.
///
/// # Errors
///
/// Returns [`Error::InvalidId`] when `id` is not a valid Reddit id.
fn video_url(id: &str) -> Result<String, Error> {
    if !is_id(id) {
        return Err(Error::InvalidId);
    }

    Ok(format!("https://v.redd.it/{id}"))
}

/// Builds the canonical URL of an i.redd.it image, rejecting an invalid path.
///
/// # Errors
///
/// Returns [`Error::InvalidImagePath`] when `path` is not a valid i.redd.it image path.
fn image_url(path: &str) -> Result<String, Error> {
    if !is_image_path(path) {
        return Err(Error::InvalidImagePath);
    }

    Ok(format!("https://i.redd.it{path}"))
}

/// Selects a redirect target the plugin can summarize, rejecting non-Reddit hosts.
fn classify_short_link_target(url: &Url) -> Result<Link, Error> {
    match classify_reddit_url(url) {
        Some(
            link @ (Link::Submission { .. }
            | Link::CommentsPage { .. }
            | Link::Comment { .. }
            | Link::Gallery(_)),
        ) => Ok(link),
        _ => Err(Error::RedirectRedditLink),
    }
}

/// Selects a submission from an API listing.
///
/// Matching URL lookups can return the original submission and its crossposts; prefer the
/// original, falling back to the first submission when only crossposts are present.
fn select_submission(item: Item) -> Result<Option<Submission>, Error> {
    let Item::Listing(listing) = item else {
        return Err(Error::InvalidResponse);
    };

    let mut crosspost = None;

    for child in listing.children {
        let Item::Submission(submission) = child else {
            continue;
        };

        // A crosspost carries its parent in `crosspost_parent_list`; keep it as a fallback and
        // return the first original submission found.
        if submission.is_crosspost() {
            crosspost.get_or_insert(submission);
        } else {
            return Ok(Some(submission));
        }
    }

    Ok(crosspost)
}

/// Builds the API path for a subreddit, rejecting a name that is not a valid subreddit name.
///
/// # Errors
///
/// Returns [`Error::InvalidSubreddit`] when `name` is not a valid subreddit name.
fn subreddit_about_path(name: &str) -> Result<String, Error> {
    if !is_subreddit(name) {
        return Err(Error::InvalidSubreddit);
    }

    Ok(format!("/r/{name}/about"))
}

/// Builds the URL of a shortened subreddit link, rejecting a subreddit name or id that would add
/// segments, a query string or a fragment to the request.
///
/// # Errors
///
/// Returns [`Error::InvalidSubreddit`] when `subreddit` is not a valid subreddit name, and
/// [`Error::InvalidId`] when `id` is not a valid Reddit id.
fn shortened_link_url(subreddit: &str, id: &str) -> Result<String, Error> {
    if !is_subreddit(subreddit) {
        return Err(Error::InvalidSubreddit);
    }

    if !is_id(id) {
        return Err(Error::InvalidId);
    }

    Ok(format!("{BASE_URL}/r/{subreddit}/s/{id}"))
}

/// Builds the URL of a shortened user link, rejecting a username or id that would add segments, a
/// query string or a fragment to the request.
///
/// # Errors
///
/// Returns [`Error::InvalidUsername`] when `username` is not a valid username, and
/// [`Error::InvalidId`] when `id` is not a valid Reddit id.
fn user_shortened_link_url(username: &str, id: &str) -> Result<String, Error> {
    if !is_username(username) {
        return Err(Error::InvalidUsername);
    }

    if !is_id(id) {
        return Err(Error::InvalidId);
    }

    Ok(format!("{BASE_URL}/u/{username}/s/{id}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Segments that would add a path, query or fragment to a request URL, or smuggle one
    /// through percent-encoding, and the empty form that is not an id or name either.
    const CRAFTED_SEGMENTS: &[&str] = &[
        "",
        "..",
        ".",
        "a/b",
        "a?x",
        "a#frag",
        "%2F",
        "%2e%2e",
        "a b",
        "a%20b",
        "a\nb",
        "/by_id/t3_1nh144u",
        "a;b",
    ];

    #[test]
    fn submission_path_accepts_ids_and_rejects_crafted_segments() {
        assert_eq!(submission_path("1nh144u").unwrap(), "/by_id/t3_1nh144u");

        // A fullname is not the bare id the API path expects.
        assert!(matches!(
            submission_path("t3_1nh144u"),
            Err(Error::InvalidId)
        ));

        for segment in CRAFTED_SEGMENTS {
            assert!(
                matches!(submission_path(segment), Err(Error::InvalidId)),
                "{segment:?} should be rejected"
            );
        }
    }

    #[test]
    fn video_url_accepts_ids_and_rejects_crafted_segments() {
        assert_eq!(
            video_url("b2l87x1pyn7h1").unwrap(),
            "https://v.redd.it/b2l87x1pyn7h1"
        );

        assert!(matches!(
            video_url("t3_b2l87x1pyn7h1"),
            Err(Error::InvalidId)
        ));

        for segment in CRAFTED_SEGMENTS {
            assert!(
                matches!(video_url(segment), Err(Error::InvalidId)),
                "{segment:?} should be rejected"
            );
        }
    }

    #[test]
    fn image_url_accepts_paths_and_rejects_crafted_segments() {
        assert_eq!(
            image_url("/gvjukykex8pf1.jpeg").unwrap(),
            "https://i.redd.it/gvjukykex8pf1.jpeg"
        );
        assert_eq!(
            image_url("/gvjukykex8pf1.GIF").unwrap(),
            "https://i.redd.it/gvjukykex8pf1.GIF"
        );

        for path in [
            "",
            "/",
            "/.",
            "/..",
            "/a/b",
            "/a?x",
            "/a#frag",
            "/%2F",
            "/a b",
            "/a\nb",
            "gvjukykex8pf1.jpeg",
        ] {
            assert!(
                matches!(image_url(path), Err(Error::InvalidImagePath)),
                "{path:?} should be rejected"
            );
        }
    }

    /// Builds a minimal submission JSON object for listing-selection tests.
    fn submission_json(id: &str, crosspost_parent: Option<serde_json::Value>) -> serde_json::Value {
        let mut value = serde_json::json!({
            "id": id,
            "subreddit": "test",
            "title": "Test",
            "ups": 1,
            "upvote_ratio": 1.0,
            "selftext": "",
            "url": "https://v.redd.it/test",
        });

        if let Some(parent) = crosspost_parent {
            value["crosspost_parent_list"] = serde_json::json!([parent]);
        }

        value
    }

    #[test]
    fn select_submission_prefers_the_original_over_a_crosspost() {
        let original = submission_json("original", None);
        let crosspost = submission_json("crosspost", Some(original.clone()));

        let listing: Item = serde_json::from_value(serde_json::json!({
            "kind": "Listing",
            "data": {
                "children": [
                    { "kind": "t3", "data": crosspost },
                    { "kind": "t3", "data": original },
                ],
            },
        }))
        .expect("the listing should deserialize");

        let selected = select_submission(listing)
            .expect("the listing should parse")
            .expect("a submission should be selected");

        assert_eq!(selected.id.as_deref(), Some("original"));
    }

    #[test]
    fn select_submission_falls_back_to_a_crosspost() {
        let parent = submission_json("parent", None);
        let crosspost = submission_json("crosspost", Some(parent));

        let listing: Item = serde_json::from_value(serde_json::json!({
            "kind": "Listing",
            "data": {
                "children": [
                    { "kind": "t3", "data": crosspost },
                ],
            },
        }))
        .expect("the listing should deserialize");

        let selected = select_submission(listing)
            .expect("the listing should parse")
            .expect("a submission should be selected");

        assert_eq!(selected.id.as_deref(), Some("crosspost"));
    }

    #[test]
    fn select_submission_returns_none_for_an_empty_listing() {
        let listing: Item = serde_json::from_value(serde_json::json!({
            "kind": "Listing",
            "data": { "children": [] },
        }))
        .expect("the listing should deserialize");

        assert!(
            select_submission(listing)
                .expect("the listing should parse")
                .is_none()
        );
    }

    #[test]
    fn subreddit_about_path_accepts_names_and_rejects_crafted_segments() {
        assert_eq!(
            subreddit_about_path("interestingasfuck").unwrap(),
            "/r/interestingasfuck/about"
        );
        assert_eq!(
            subreddit_about_path("some_sub").unwrap(),
            "/r/some_sub/about"
        );

        for segment in CRAFTED_SEGMENTS {
            assert!(
                matches!(subreddit_about_path(segment), Err(Error::InvalidSubreddit)),
                "{segment:?} should be rejected"
            );
        }
    }

    #[test]
    fn shortened_link_url_accepts_names_and_ids_and_rejects_crafted_segments() {
        assert_eq!(
            shortened_link_url("linuxmemes", "dmwUYLKTjd").unwrap(),
            "https://www.reddit.com/r/linuxmemes/s/dmwUYLKTjd"
        );

        assert!(matches!(
            shortened_link_url("a/b", "dmwUYLKTjd"),
            Err(Error::InvalidSubreddit)
        ));
        assert!(matches!(
            shortened_link_url("linuxmemes", "t3_dmwUYLKTjd"),
            Err(Error::InvalidId)
        ));

        for segment in CRAFTED_SEGMENTS {
            assert!(
                matches!(
                    shortened_link_url("linuxmemes", segment),
                    Err(Error::InvalidId)
                ),
                "{segment:?} should be rejected"
            );
        }
    }

    #[test]
    fn user_shortened_link_url_accepts_names_and_ids_and_rejects_crafted_segments() {
        assert_eq!(
            user_shortened_link_url("some_user", "dmwUYLKTjd").unwrap(),
            "https://www.reddit.com/u/some_user/s/dmwUYLKTjd"
        );
        assert_eq!(
            user_shortened_link_url("some-user", "dmwUYLKTjd").unwrap(),
            "https://www.reddit.com/u/some-user/s/dmwUYLKTjd"
        );

        assert!(matches!(
            user_shortened_link_url("a/b", "dmwUYLKTjd"),
            Err(Error::InvalidUsername)
        ));
        assert!(matches!(
            user_shortened_link_url("some_user", "t3_dmwUYLKTjd"),
            Err(Error::InvalidId)
        ));

        for segment in CRAFTED_SEGMENTS {
            assert!(
                matches!(
                    user_shortened_link_url("some_user", segment),
                    Err(Error::InvalidId)
                ),
                "{segment:?} should be rejected"
            );
        }
    }

    #[test]
    fn short_link_target_accepts_only_reddit_summarizable_links() {
        for (url, case) in [
            (
                "https://www.reddit.com/r/rust/comments/1abc/title",
                "submission",
            ),
            ("https://np.reddit.com/comments/1abc", "comments page"),
            ("https://www.reddit.com/gallery/1abc", "gallery"),
            (
                "https://www.reddit.com/r/rust/comments/1abc/title/def456/",
                "comment",
            ),
            ("https://redd.it/1abc", "redd.it short link"),
        ] {
            let url = Url::parse(url).expect("the URL parses");
            let link = classify_short_link_target(&url)
                .unwrap_or_else(|error| panic!("{case}: {url} should classify: {error}"));

            assert!(
                matches!(
                    link,
                    Link::Submission { .. }
                        | Link::CommentsPage { .. }
                        | Link::Comment { .. }
                        | Link::Gallery(_)
                ),
                "{case}: unexpected link {link:?}"
            );
        }

        for (url, case) in [
            (
                "https://example.org/r/rust/comments/1abc/title",
                "off-host submission",
            ),
            (
                "https://i.redd.it/r/rust/comments/1abc",
                "off-host media path",
            ),
            ("https://www.reddit.com/user/some_user", "user profile"),
            ("https://www.reddit.com/r/rust", "subreddit"),
        ] {
            let url = Url::parse(url).expect("the URL parses");

            assert!(
                matches!(
                    classify_short_link_target(&url),
                    Err(Error::RedirectRedditLink)
                ),
                "{case}: {url} should be rejected"
            );
        }
    }

    /// Starts a loopback server that answers one request with `response` and returns its URL.
    async fn one_shot_response(response: &'static str) -> String {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("the test listener binds");
        let addr = listener.local_addr().expect("the listener has an address");

        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("the request arrives");
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request).await;
            stream
                .write_all(response.as_bytes())
                .await
                .expect("the response is written");
        });

        format!("http://{addr}/short")
    }

    #[tokio::test]
    async fn resolve_short_url_classifies_the_location_and_rejects_non_reddit_hosts() {
        let client = Client::try_new("client id", "client secret").expect("the client builds");

        let off_host = one_shot_response(
            "HTTP/1.1 302 Found\r\nLocation: https://example.org/r/rust/comments/1abc/title\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(matches!(
            client.resolve_short_url(&off_host).await,
            Err(Error::RedirectRedditLink)
        ));

        let gallery = one_shot_response(
            "HTTP/1.1 302 Found\r\nLocation: https://www.reddit.com/gallery/1abc\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(matches!(
            client.resolve_short_url(&gallery).await,
            Ok(Link::Gallery(id)) if id == "1abc"
        ));

        let missing =
            one_shot_response("HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
        let redirect = match client.resolve_short_url(&missing).await {
            Err(Error::InvalidRedirect(error)) => error,
            other => panic!("expected InvalidRedirect, got {other:?}"),
        };
        assert_eq!(
            redirect.to_string(),
            "the response did not contain a location header"
        );
        assert_eq!(
            std::error::Error::source(&Error::InvalidRedirect(redirect))
                .map(ToString::to_string)
                .as_deref(),
            Some("the response did not contain a location header")
        );
    }

    /// The public methods reject a crafted segment before any token or HTTP work, so the mapped
    /// error reaches the caller instead of a request to an unintended path.
    #[tokio::test]
    async fn send_json_maps_not_found_error_status_and_response_bodies() {
        let client = Client::try_new("client id", "client secret").expect("the client builds");

        let missing = one_shot_response(
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )
        .await;
        let request = client.credentials.client().get(&missing);
        assert!(matches!(
            client
                .send_json(request, Error::DeserializeSubmission)
                .await,
            Ok(None)
        ));

        let failed = one_shot_response(
            "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )
        .await;
        let request = client.credentials.client().get(&failed);
        match client
            .send_json(request, Error::DeserializeSubmission)
            .await
        {
            Err(Error::Http(status)) => assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR),
            other => panic!("expected Http, got {other:?}"),
        }

        let listing = one_shot_response(
            "HTTP/1.1 200 OK\r\nContent-Length: 41\r\nConnection: close\r\n\r\n\
             {\"kind\":\"Listing\",\"data\":{\"children\":[]}}",
        )
        .await;
        let request = client.credentials.client().get(&listing);
        assert!(matches!(
            client
                .send_json(request, Error::DeserializeSubmission)
                .await,
            Ok(Some(Item::Listing(_)))
        ));

        let invalid = one_shot_response(
            "HTTP/1.1 200 OK\r\nContent-Length: 21\r\nConnection: close\r\n\r\n\
             <html>not json</html>",
        )
        .await;
        let request = client.credentials.client().get(&invalid);
        assert!(matches!(
            client
                .send_json(request, Error::DeserializeSubmission)
                .await,
            Err(Error::DeserializeSubmission(_))
        ));
    }

    #[tokio::test]
    async fn methods_reject_crafted_segments_before_the_request() {
        let client = Client::try_new("client id", "client secret").expect("the client builds");

        assert!(matches!(
            client.submission("a/b").await,
            Err(Error::InvalidId)
        ));
        assert!(matches!(client.video("%2F").await, Err(Error::InvalidId)));
        assert!(matches!(
            client.subreddit_about_info("a b").await,
            Err(Error::InvalidSubreddit)
        ));
        assert!(matches!(
            client.resolve_shortened_link("../x", "dmwUYLKTjd").await,
            Err(Error::InvalidSubreddit)
        ));
        assert!(matches!(
            client.resolve_shortened_link("linuxmemes", "a?x").await,
            Err(Error::InvalidId)
        ));
        assert!(matches!(
            client
                .resolve_user_shortened_link("../x", "dmwUYLKTjd")
                .await,
            Err(Error::InvalidUsername)
        ));
        assert!(matches!(
            client.resolve_user_shortened_link("some_user", "a?x").await,
            Err(Error::InvalidId)
        ));
    }
}
