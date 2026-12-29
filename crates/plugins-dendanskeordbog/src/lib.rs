//! Looks up Danish words in Den Danske Ordbog.
//!
//! The `.ddo <word>` command queries the dictionary's web service through the `dendanskeordbog`
//! crate and replies with the headword and phonetics of the first matching entry, its part of
//! speech, inflection (Bøjning), origin (Oprindelse), first definition, and an example sentence
//! (Eksempel). No results and lookup errors are sent as a plain reply.
//!
//! The inflection, etymology, and example are optional; each is shown by default and can be
//! turned off in `[plugins.dendanskeordbog]`.

use std::fmt::Write;

use dendanskeordbog::DictionaryDocument;
use serde::{Deserialize, Serialize};

use zeta_plugin::irc::{
    emphasized, labeled_reply_prefix, plain_reply, send_lookup_reply, unstyle_text,
};
use zeta_plugin::{Client, CommandEvent, Context, ZetaError, plugin};

/// Settings for the dendanskeordbog plugin, from its `[plugins.dendanskeordbog]` configuration
/// section.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    /// Whether to show the morphology (inflection) of the entry.
    pub show_morphology: bool,
    /// Whether to show the etymology (origin) of the entry.
    pub show_etymology: bool,
    /// Whether to show an example sentence for the definition.
    pub show_examples: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            show_morphology: true,
            show_etymology: true,
            show_examples: true,
        }
    }
}

/// Formats a failed dictionary lookup.
///
/// A `404` means the word has no entry; every other failure, including a missing page element,
/// is reduced to the context, because the caller logs the error.
fn lookup_reply(error: &dendanskeordbog::Error) -> String {
    if error.is_not_found() {
        "No results".to_owned()
    } else {
        "could not look up the word".to_owned()
    }
}

/// The Den Danske Ordbog plugin: looks up Danish words on behalf of `.ddo` commands.
#[derive(Debug)]
pub struct DenDanskeOrdbog {
    client: dendanskeordbog::Client,
    settings: Settings,
}

fn format_message(document: &DictionaryDocument, settings: &Settings) -> String {
    let Some(entry) = document.entries.first() else {
        return plain_reply("No results");
    };

    let mut message = labeled_reply_prefix("DDO");
    let _ = write!(message, "{}", unstyle_text(&entry.head.keyword));

    if let Some(phonetic) = &entry.phonetic {
        let _ = write!(message, " {}", unstyle_text(phonetic));
    }

    let pos = unstyle_text(&entry.pos);
    let _ = write!(message, " ({})", emphasized(&pos));

    if settings.show_morphology
        && let Some(inflection) = &entry.morphology
    {
        let inflection = unstyle_text(inflection);
        let _ = write!(
            message,
            " Bøjning:{}",
            emphasized(format_args!(" {inflection}"))
        );
    }

    if settings.show_etymology
        && let Some(etymology) = &entry.etymology
    {
        let etymology = unstyle_text(etymology);
        let _ = write!(
            message,
            " Oprindelse:{}",
            emphasized(format_args!(" {etymology}"))
        );
    }

    if let Some(definition) = &entry.definitions.first() {
        let description = unstyle_text(&definition.description);
        let _ = write!(
            message,
            " Definition:{}",
            emphasized(format_args!(" {description}"))
        );

        if settings.show_examples
            && let Some(example) = &definition.examples.first()
        {
            let example = unstyle_text(example);
            let _ = write!(
                message,
                " Eksempel:{}",
                emphasized(format_args!(" {example}"))
            );
        }
    }

    message
}

#[plugin(name = "dendanskeordbog", settings = Settings)]
impl DenDanskeOrdbog {
    // The `Plugin` trait requires the constructor to return `Result`, even when initialization
    // cannot fail.
    fn new(ctx: &Context, settings: &Settings) -> Result<Self, ZetaError> {
        let http_client = ctx.http().clone();
        let client = dendanskeordbog::Client::with_client(http_client);

        Ok(Self {
            client,
            settings: settings.clone(),
        })
    }

    /// Replies to `.ddo` with the dictionary entry of the queried word.
    #[command(
        ".ddo",
        "Look up a word in Den Danske Ordbog",
        event,
        usage_hint = "<query>"
    )]
    async fn lookup(
        &self,
        _ctx: &Context,
        client: &Client,
        command: &CommandEvent,
    ) -> Result<(), ZetaError> {
        send_lookup_reply(
            client,
            command.channel(),
            self.client.query(command.args()),
            |document| format_message(&document, &self.settings),
            |error| {
                zeta_plugin::log_lookup_failure!(
                    error,
                    matches!(
                        error,
                        dendanskeordbog::Error::Request(_) | dendanskeordbog::Error::Status(_)
                    ),
                    "ddo lookup failed"
                );

                plain_reply(lookup_reply(&error))
            },
        )
        .await?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use dendanskeordbog::types::{DictionaryEntry, Head};

    use super::*;
    use zeta_test_support::settings_tests;

    settings_tests! {
        Settings,
        settings,
        default: {
            assert!(settings.show_morphology);
            assert!(settings.show_etymology);
            assert!(settings.show_examples);
        }
        deserialize: {
            "show_morphology": false,
            "show_etymology": false,
            "show_examples": false,
        } assert: {
            assert!(!settings.show_morphology);
            assert!(!settings.show_etymology);
            assert!(!settings.show_examples);
        }
    }

    #[test]
    fn format_message_leads_with_the_word() {
        let document = DictionaryDocument {
            entries: vec![DictionaryEntry {
                id: "11006626".to_owned(),
                head: Head {
                    keyword: "skid".to_owned(),
                    audio: None,
                },
                pos: "substantiv, fælleskøn".to_owned(),
                morphology: None,
                phonetic: Some("[ˈsgiðˀ]".to_owned()),
                definitions: Vec::new(),
                etymology: None,
                idioms: Vec::new(),
            }],
        };

        let message = format_message(&document, &Settings::default());

        assert!(
            message.starts_with(&format!("{}skid [", labeled_reply_prefix("DDO"))),
            "unexpected reply: {message:?}"
        );
    }

    #[test]
    fn lookup_reply_treats_a_missing_element_as_a_failure() {
        let reply = lookup_reply(&dendanskeordbog::Error::MissingElement("head".to_owned()));

        assert_eq!(reply, "could not look up the word");
    }

    #[test]
    fn lookup_reply_hides_internal_errors() {
        let reply = lookup_reply(&dendanskeordbog::Error::Parse("boom".to_owned()));

        assert_eq!(reply, "could not look up the word");
        assert!(!reply.contains("boom"));
    }
}
