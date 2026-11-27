use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::json::ValueExt;

use super::{
    attachment, embed, reaction, sticker, truncate,
    user::User,
    wire::{MessageData, MessageFlags, MessageType, ReferenceType},
};

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Message {
    pub id: String, // M1-M75, M165-M313: the 15-field message projection.
    pub channel_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<String>, // M3: omitted when absent.
    pub author: String,
    pub author_id: String,
    pub timestamp: String,
    /// Mentions are shown as @name and #channel.
    pub content: String, // M11, M291: mentions are rewritten into content.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edited: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    /// "author: text" of the message this one replies to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_preview: Option<String>, // M28-M32, M310-M311: preview format and 200-char cut.
    /// The content was forwarded from another message.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub forwarded: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>, // M178-M201: attachment URLs only.
    /// Titles/descriptions of embeds (link previews, bot cards).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub embeds: Vec<String>, // M202-M221: title and description only.
    /// "emoji count" for each reaction.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<String>, // M252-M265: emoji name and count only.
    /// Original Discord fields with structured values and unrecognized additions preserved.
    pub details: MessageData,
}

impl From<&Value> for Message {
    fn from(v: &Value) -> Self {
        let details: MessageData = MessageData::deserialize(v).unwrap_or_default();
        let author = User::from(&v["author"]); // M165; M1-M75, M165-M313: every field listed in 01-message-metadata.md but absent here is dropped.
        // A forward carries its content in a snapshot of the original message. // M26, M33-M43: forward snapshot handling.
        let snapshot = &v["message_snapshots"][0]["message"];
        let reference_kind = details
            .message_reference
            .value()
            .and_then(|reference| reference.kind.value());
        let forwarded = match reference_kind {
            Some(kind) => *kind == ReferenceType::Forward,
            None => snapshot.is_object(),
        };
        let body = if forwarded && snapshot.is_object() {
            snapshot
        } else {
            v
        };
        let reply = match details.kind.value() {
            Some(MessageType::Reply | MessageType::ContextMenuCommand) => true,
            None => !v["type"].is_number(),
            _ => false,
        } && !forwarded
            && !details
                .flags
                .value()
                .is_some_and(|flags| flags.contains(MessageFlags::IS_CROSSPOST));
        let referenced = &v["referenced_message"];
        Self {
            id: v["id"].string(),
            channel_id: v["channel_id"].string(),
            guild_id: v["guild_id"].opt_string(), // M3
            author: match &author.display_name {
                Some(name) => format!("{name} (@{})", author.username), // M165: display name and username flattened into one string.
                None => author.username.clone(),
            },
            author_id: author.id,
            timestamp: v["timestamp"].string(),
            content: readable_content(body), // M11, M279-M308: token rewriting.
            edited: v["edited_timestamp"].opt_string(), // M73
            reply_to: v["message_reference"]["message_id"] // M23-M26: only message_id, and never for a forward.
                .opt_string()
                .filter(|_| reply),
            reply_preview: (reply && referenced.is_object()).then(|| {
                let text = truncate(&readable_content(referenced), 200); // M27-M32: null referenced_message is indistinguishable from absent.
                format!("{}: {text}", referenced["author"]["username"].string())
            }),
            forwarded,
            pinned: v["pinned"] == true, // M44, M276: pinned boolean; pinned_at is dropped.
            attachments: attachment::urls(&body["attachments"]), // M178-M201
            embeds: body["embeds"].items().filter_map(embed::summary).collect(), // M202-M221
            reactions: reaction::summaries(&v["reactions"]), // M252-M265
            details,
        }
    }
}

/// Message text with user mentions as `@username` and stickers named.
pub(super) fn readable_content(message: &Value) -> String {
    let mut text = message["content"].string(); // M11-M13, M279-M308: only user mentions and sticker names are rewritten.
    for user in message["mentions"].items() {
        let (id, name) = (user["id"].string(), user["username"].string());
        text = text
            .replace(&format!("<@{id}>"), &format!("@{name}"))
            .replace(&format!("<@!{id}>"), &format!("@{name}"));
    }
    sticker::append_names(&mut text, &message["sticker_items"]);
    text
}

#[derive(Serialize, JsonSchema)]
pub struct SearchResult {
    pub total_results: u64, // M269-M275, T54: total_results plus messages.
    pub messages: Vec<Message>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::wire::Field;
    use super::*;

    const FIXTURE: &str =
        include_str!("../../tests/fixtures/discord/rest/d3a-message-metadata.json");

    fn assert_details_round_trip(fixture: &str) -> Vec<Message> {
        let bodies: Vec<Value> = serde_json::from_str(fixture).unwrap();
        bodies
            .iter()
            .map(|body| {
                let output = Message::from(body);
                let serialized = serde_json::to_value(&output).unwrap();
                assert_eq!(&serialized["details"], body);
                output
            })
            .collect()
    }

    #[test]
    fn metadata_references_and_unknowns_round_trip() {
        let messages = assert_details_round_trip(FIXTURE);
        let reply = &messages[0];
        assert!(matches!(reply.details.referenced_message, Field::Null));
        assert_eq!(reply.details.kind.value(), Some(&MessageType::Reply));
        assert_eq!(reply.reply_to.as_deref(), Some("7"));

        let forward = &messages[1];
        assert!(matches!(forward.details.referenced_message, Field::Missing));
        assert_eq!(
            forward.details.kind.value(),
            Some(&MessageType::Unknown(9876))
        );
        assert!(forward.forwarded && forward.reply_to.is_none());

        for fixture in [
            include_str!("../../tests/fixtures/discord/rest/message-references.json"),
            include_str!("../../tests/fixtures/discord/rest/message-forward-compatible.json"),
            include_str!("../../tests/fixtures/discord/rest/message-types.json"),
            include_str!("../../tests/fixtures/discord/rest/message-types-local-compatible.json"),
            include_str!("../../tests/fixtures/discord/rest/message-flags.json"),
            include_str!("../../tests/fixtures/discord/rest/message-unknown-type-flag.json"),
        ] {
            assert_details_round_trip(fixture);
        }
    }

    #[test]
    fn media_components_polls_reactions_and_stickers_round_trip() {
        for fixture in [
            include_str!("../../tests/fixtures/discord/rest/message-attachments.json"),
            include_str!("../../tests/fixtures/discord/rest/message-embeds.json"),
            include_str!("../../tests/fixtures/discord/rest/message-components-v1.json"),
            include_str!("../../tests/fixtures/discord/rest/message-components-v2.json"),
            include_str!("../../tests/fixtures/discord/rest/message-polls.json"),
            include_str!("../../tests/fixtures/discord/rest/message-poll-layout-compatible.json"),
            include_str!("../../tests/fixtures/discord/rest/message-reactions.json"),
            include_str!("../../tests/fixtures/discord/rest/message-stickers.json"),
        ] {
            assert_details_round_trip(fixture);
        }

        let messages = assert_details_round_trip(include_str!(
            "../../tests/fixtures/discord/rest/message-attachments.json"
        ));
        let attachment = &messages[0].details.attachments.value().unwrap()[0];
        assert!(attachment.is_spoiler());
        assert_eq!(attachment.expires_at(), Some(0x70db_d880));
    }

    #[test]
    fn messages_resolve_mentions_replies_and_forwards() {
        let reply = Message::from(&json!({
            "id": "3", "channel_id": "9", "author": {"id": "1", "username": "a"},
            "content": "hi <@2>", "mentions": [{"id": "2", "username": "bob"}],
            "referenced_message": {
                "author": {"username": "bob"}, "content": "yo <@1>",
                "mentions": [{"id": "1", "username": "a"}],
            },
            "message_reference": {"message_id": "2"},
        }));
        assert_eq!(reply.content, "hi @bob");
        assert_eq!(reply.reply_preview.as_deref(), Some("bob: yo @a"));

        let forward = Message::from(&json!({
            "id": "4", "channel_id": "9", "author": {"id": "1", "username": "a"}, "content": "",
            "message_reference": {"type": 1, "message_id": "77"},
            "message_snapshots": [{"message": {"content": "original", "attachments": [{"url": "u"}]}}],
        }));
        assert!(forward.forwarded && forward.reply_to.is_none());
        assert_eq!(forward.content, "original");
        assert_eq!(forward.attachments, ["u"]);
    }
}
