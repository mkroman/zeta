//! Formats IMDb resources as IRC messages.
//!
//! The scaffolding (labels, parentheses, separators) is colored cyan and the actual values have
//! their color reset, with each value re-entering the cyan mode for the scaffolding that follows.

use std::fmt::Write;
use std::sync::OnceLock;

use zeta_plugin::irc;
use zeta_plugin::irc::{BOLD, COLOR, REPLY_MARKER, RESET, emphasized};

use super::model::{Person, Title};
use zeta_utils::text::{TruncatableExt, format_number};

/// The prefix all IMDb replies start with.
///
/// Every fragment is a formatting constant, so it is formatted once per process instead of
/// once per reply.
static PREFIX: OnceLock<String> = OnceLock::new();

/// Returns the prefix all IMDb replies start with: the reply marker, a bold `IMDb` label and a
/// cyan colon.
///
/// Unlike [`labeled_reply_prefix`](zeta_plugin::irc::labeled_reply_prefix), the colon renders
/// cyan and the prefix carries no trailing space: the builders below append space-led segments,
/// so a trailing space here would double up.
#[must_use]
pub(crate) fn prefix() -> &'static str {
    PREFIX
        .get_or_init(|| format!("{REPLY_MARKER}{RESET}{BOLD} IMDb{BOLD}{COLOR}:{RESET}"))
        .as_str()
}

/// Formats the details of `title` as a single IRC message.
#[must_use]
pub fn format_title(title: &Title) -> String {
    let prefix = prefix();
    let mut message = String::with_capacity(prefix.len() + 256);
    message.push_str(prefix);

    // Episodes are prefixed with their series and season/episode marker
    // (e.g. `Breaking Bad S01E01: Pilot`).
    if let Some(series) = title.series.as_ref().filter(|_| title.is_episode()) {
        if let Some(series_title) = &series.title {
            let _ = write!(message, " {}{COLOR}", irc::unstyle_text(series_title));
        }

        if let Some(marker) = series.episode_marker() {
            let _ = write!(message, " {marker}:{RESET}");
        }
    }

    let name = title
        .title
        .as_deref()
        .or(title.original_title.as_deref())
        .unwrap_or(&title.id);
    let _ = write!(message, " {}{COLOR}", irc::unstyle_text(name));
    write_years(&mut message, title.year, title.end_year);

    if let Some(plot) = &title.plot {
        let _ = write!(
            message,
            " Plot:{}",
            emphasized(format_args!(" {}", irc::unstyle_text(plot)))
        );
    }

    if let Some(rating) = title.rating {
        let _ = write!(
            message,
            " Rating:{}/{}",
            emphasized(format_args!(" {rating:.1}")),
            emphasized("10")
        );
        let _ = write!(
            message,
            " ({} votes)",
            emphasized(format_number(title.votes.unwrap_or_default()))
        );
    }

    if !title.genres.is_empty() {
        let _ = write!(message, " Genres:");

        for (index, genre) in title.genres.iter().enumerate() {
            if index > 0 {
                let _ = write!(message, ",");
            }

            let _ = write!(
                message,
                "{}",
                emphasized(format_args!(" {}", irc::unstyle_text(genre)))
            );
        }
    }

    let _ = write!(message, " URL:{RESET} https://imdb.com/title/{}", title.id);

    message
}

/// Formats the details of `person` as a single IRC message.
#[must_use]
pub fn format_person(person: &Person) -> String {
    let prefix = prefix();
    let mut message = String::with_capacity(prefix.len() + 256);
    message.push_str(prefix);
    let name = person.name.as_deref().unwrap_or(&person.id);
    let _ = write!(message, " {}{COLOR}", irc::unstyle_text(name));
    write_life_years(&mut message, person.birth_year, person.death_year);

    if !person.known_for.is_empty() {
        let _ = write!(message, " Known for:");

        for (index, title) in person.known_for.iter().enumerate() {
            if index > 0 {
                let _ = write!(message, ",");
            }

            let name = title.title.as_deref().unwrap_or(&title.id);
            let _ = write!(
                message,
                "{}",
                emphasized(format_args!(" {}", irc::unstyle_text(name)))
            );
            write_years(&mut message, title.year, title.end_year);
        }
    }

    if let Some(bio) = &person.bio {
        let bio = irc::unstyle_text(bio);
        let _ = write!(
            message,
            " Bio:{}",
            emphasized(format_args!(" {}", bio.truncate_with_suffix(250, "…")))
        );
    }

    let _ = write!(message, " URL:{RESET} https://imdb.com/name/{}", person.id);

    message
}

/// Writes the release years of a title as `(2008)` or `(2005–2013)`.
fn write_years(message: &mut String, year: Option<i32>, end_year: Option<i32>) {
    let _ = match (year, end_year) {
        (Some(year), Some(end_year)) if end_year != year => {
            write!(message, " ({}–{})", emphasized(year), emphasized(end_year))
        }
        (Some(year), _) => write!(message, " ({})", emphasized(year)),
        (None, Some(end_year)) => write!(message, " (?–{})", emphasized(end_year)),
        (None, None) => Ok(()),
    };
}

/// Writes the lifespan of a person as `(b. 1956)`, `(1925–2012)` or `(d. 2012)`.
fn write_life_years(message: &mut String, birth_year: Option<i32>, death_year: Option<i32>) {
    let _ = match (birth_year, death_year) {
        (Some(birth), Some(death)) => {
            write!(message, " ({}–{})", emphasized(birth), emphasized(death))
        }
        (Some(birth), None) => write!(message, " ({})", emphasized(format_args!("b. {birth}"))),
        (None, Some(death)) => write!(message, " ({})", emphasized(format_args!("d. {death}"))),
        (None, None) => Ok(()),
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::SeriesInfo;

    #[test]
    fn format_title_matches_expected_layout() {
        let title = Title {
            id: "tt14663588".to_string(),
            title: Some("Peggle Nights".to_string()),
            original_title: Some("Peggle Nights".to_string()),
            title_type: Some("Video Game".to_string()),
            year: Some(2008),
            end_year: None,
            rating: Some(7.6),
            votes: Some(51),
            plot: Some("Downloadable follow-up to the original \"Peggle (2007)\".".to_string()),
            genres: vec![
                "Action".to_string(),
                "Adventure".to_string(),
                "Family".to_string(),
            ],
            series: None,
        };

        assert_eq!(
            format_title(&title),
            "\x0310>\x0f\x02 IMDb\x02\x0310:\x0f Peggle Nights\x0310 (\x0f2008\x0310) Plot:\x0f Downloadable follow-up to the original \"Peggle (2007)\".\x0310 Rating:\x0f 7.6\x0310/\x0f10\x0310 (\x0f51\x0310 votes) Genres:\x0f Action\x0310,\x0f Adventure\x0310,\x0f Family\x0310 URL:\x0f https://imdb.com/title/tt14663588"
        );
    }

    #[test]
    fn format_episode_is_prefixed_with_series_and_marker() {
        let title = Title {
            id: "tt0959621".to_string(),
            title: Some("Pilot".to_string()),
            title_type: Some("TV Episode".to_string()),
            year: Some(2008),
            rating: Some(9.1),
            votes: Some(29_553),
            plot: Some("When an unassuming high school chemistry teacher learns he has cancer, he turns to a life of crime.".to_string()),
            series: Some(SeriesInfo {
                id: "tt0903747".to_string(),
                title: Some("Breaking Bad".to_string()),
                season: Some("1".to_string()),
                number: Some("1".to_string()),
            }),
            ..Title::default()
        };

        let formatted = irc::strip_formatting(&format_title(&title));

        assert!(
            formatted.starts_with("> IMDb: Breaking Bad S01E01: Pilot (2008)"),
            "{formatted}"
        );
        assert!(
            formatted.contains("Plot: When an unassuming high school chemistry teacher"),
            "{formatted}"
        );
        assert!(
            formatted.contains("Rating: 9.1/10 (29,553 votes)"),
            "{formatted}"
        );
        assert!(
            formatted.ends_with("URL: https://imdb.com/title/tt0959621"),
            "{formatted}"
        );
    }

    #[test]
    fn format_ignores_series_info_for_non_episodes() {
        let title = Title {
            id: "tt1375666".to_string(),
            title: Some("Inception".to_string()),
            title_type: Some("Movie".to_string()),
            year: Some(2010),
            series: Some(SeriesInfo {
                id: "tt0903747".to_string(),
                title: Some("Breaking Bad".to_string()),
                season: Some("1".to_string()),
                number: Some("1".to_string()),
            }),
            ..Title::default()
        };

        let formatted = irc::strip_formatting(&format_title(&title));

        assert!(formatted.contains("Inception (2010)"), "{formatted}");
        assert!(!formatted.contains("Breaking Bad"), "{formatted}");
    }

    #[test]
    fn format_title_omits_missing_fields() {
        let title = Title {
            id: "tt0000001".to_string(),
            ..Title::default()
        };

        let formatted = irc::strip_formatting(&format_title(&title));

        assert!(formatted.starts_with("> IMDb: tt0000001"), "{formatted}");
        assert!(
            formatted.ends_with("URL: https://imdb.com/title/tt0000001"),
            "{formatted}"
        );
        for absent in ["Plot:", "Rating:", "Genres:", "("] {
            assert!(!formatted.contains(absent), "{absent} in {formatted}");
        }
    }

    #[test]
    fn format_title_writes_release_years() {
        let cases = [
            (Some(2008), None, "(2008)"),
            (Some(2005), Some(2013), "(2005–2013)"),
            (Some(2005), Some(2005), "(2005)"),
            (None, Some(2013), "(?–2013)"),
            (None, None, ""),
        ];

        for (year, end_year, years) in cases {
            let title = Title {
                id: "tt1".to_string(),
                title: Some("Title".to_string()),
                year,
                end_year,
                ..Title::default()
            };
            let formatted = irc::strip_formatting(&format_title(&title));
            let years = if years.is_empty() {
                String::new()
            } else {
                format!(" {years}")
            };

            assert!(
                formatted.contains(&format!("Title{years} URL:")),
                "{year:?}/{end_year:?}: {formatted}"
            );
        }
    }

    #[test]
    fn format_person_matches_expected_layout() {
        let person = Person {
            id: "nm0186505".to_string(),
            name: Some("Bryan Cranston".to_string()),
            birth_year: Some(1956),
            death_year: None,
            bio: Some("Bryan Lee Cranston was born on March 7, 1956.".to_string()),
            known_for: vec![Title {
                id: "tt0903747".to_string(),
                title: Some("Breaking Bad".to_string()),
                year: Some(2008),
                end_year: Some(2013),
                ..Title::default()
            }],
        };

        assert_eq!(
            format_person(&person),
            "\x0310>\x0f\x02 IMDb\x02\x0310:\x0f Bryan Cranston\x0310 (\x0fb. 1956\x0310) Known for:\x0f Breaking Bad\x0310 (\x0f2008\x0310–\x0f2013\x0310) Bio:\x0f Bryan Lee Cranston was born on March 7, 1956.\x0310 URL:\x0f https://imdb.com/name/nm0186505"
        );
    }

    #[test]
    fn format_person_truncates_bio() {
        let person = Person {
            id: "nm0000138".to_string(),
            name: Some("Leo".to_string()),
            bio: Some("x".repeat(300)),
            ..Person::default()
        };

        let formatted = irc::strip_formatting(&format_person(&person));
        let bio = formatted
            .split("Bio: ")
            .nth(1)
            .and_then(|rest| rest.split(" URL:").next())
            .expect("bio segment");

        assert_eq!(bio.trim_end_matches('…').chars().count(), 250);
        assert!(bio.ends_with('…'), "{formatted}");
        assert!(
            formatted.ends_with("URL: https://imdb.com/name/nm0000138"),
            "{formatted}"
        );
    }

    #[test]
    fn format_person_writes_life_years() {
        let cases = [
            (Some(1956), None, "(b. 1956)"),
            (Some(1925), Some(2012), "(1925–2012)"),
            (None, Some(2012), "(d. 2012)"),
            (None, None, ""),
        ];

        for (birth_year, death_year, years) in cases {
            let person = Person {
                id: "nm1".to_string(),
                name: Some("Person".to_string()),
                birth_year,
                death_year,
                ..Person::default()
            };
            let formatted = irc::strip_formatting(&format_person(&person));
            let years = if years.is_empty() {
                String::new()
            } else {
                format!(" {years}")
            };

            assert!(
                formatted.contains(&format!("Person{years} URL:")),
                "{birth_year:?}/{death_year:?}: {formatted}"
            );
        }
    }
}
