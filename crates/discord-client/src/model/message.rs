use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    render,
    wire::{MessageData, PinData, PinPageData, SearchData},
};

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Message {
    pub id: String,
    pub channel_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<String>,
    pub author: String,
    pub author_id: String,
    pub timestamp: String,
    /// Readable content. Mentions with available names are resolved. Original
    /// text, including mention IDs and Markdown, is in `details.content`.
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edited: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    /// "author: text" of the message this one replies to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_preview: Option<String>,
    /// The content was forwarded from another message.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub forwarded: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// Pin time when supplied by the pin endpoint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned_at: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    /// Titles/descriptions of embeds (link previews, bot cards).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub embeds: Vec<String>,
    /// "emoji count" for each reaction.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<String>,
    /// Human-readable context for Discord system messages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_notice: Option<String>,
    /// Original Discord fields with structured values and unrecognized additions preserved.
    details: MessageData,
}

impl From<&Value> for Message {
    fn from(value: &Value) -> Self {
        Self::from_data(MessageData::deserialize(value).unwrap_or_default())
    }
}

impl Message {
    /// The readable text and the reply preview, for naming mentions in place.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        std::iter::once(&mut self.content).chain(self.reply_preview.as_mut())
    }

    /// Inbox preview with the display name, edit time, and readable content.
    /// `limit` bounds the excerpt. `None` keeps the whole text.
    #[must_use]
    pub fn author_line(&self, limit: Option<usize>) -> String {
        render::preview(&self.details, limit)
    }

    pub(super) fn from_data(details: MessageData) -> Self {
        let forwarded = render::is_forward(&details);
        let body = forwarded
            .then(|| render::forward_snapshot(&details))
            .flatten()
            .unwrap_or(&details);
        let reply = render::is_reply(&details, forwarded);
        let reply_to = if reply {
            details
                .message_reference
                .value()
                .and_then(|reference| reference.message_id.value())
                .cloned()
        } else {
            None
        };
        let reply_preview = if reply {
            details
                .referenced_message
                .value()
                .map(|referenced| render::preview(referenced, None))
        } else {
            None
        };
        Self {
            id: details.id.value().cloned().unwrap_or_default(),
            channel_id: details.channel_id.value().cloned().unwrap_or_default(),
            guild_id: details.guild_id.value().cloned(),
            author: render::author(&details),
            author_id: details
                .author
                .value()
                .and_then(|user| user.id.value())
                .cloned()
                .unwrap_or_default(),
            timestamp: details.timestamp.value().cloned().unwrap_or_default(),
            content: render::display_text(body),
            edited: details.edited_timestamp.value().cloned(),
            reply_to,
            reply_preview,
            forwarded,
            pinned: details.pinned.value() == Some(&true),
            pinned_at: details.pinned_at.value().cloned(),
            attachments: body
                .attachments
                .value()
                .into_iter()
                .flatten()
                .map(|attachment| attachment.cdn_url().unwrap_or_default().to_owned())
                .collect(),
            embeds: body
                .embeds
                .value()
                .into_iter()
                .flatten()
                .filter_map(|embed| render::embed_summary(embed, body))
                .collect(),
            reactions: details
                .reactions
                .value()
                .into_iter()
                .flatten()
                .map(|reaction| {
                    let count = reaction.count.value().copied().unwrap_or_default();
                    let name = reaction.emoji.value().and_then(|emoji| {
                        emoji
                            .name
                            .value()
                            .cloned()
                            .or_else(|| emoji.id.value().map(|id| format!("emoji {id}")))
                    });
                    let name = name.as_deref().unwrap_or("Unknown emoji");
                    format!("{name} {count}")
                })
                .collect(),
            system_notice: render::system_notice(&details),
            details,
        }
    }

    /// Project a pin item while retaining its pin time. Omitted reaction data
    /// remains absent in `details.reactions`.
    #[must_use]
    pub fn from_pin(value: &Value) -> Option<Self> {
        Self::project_pin(&PinData::deserialize(value).ok()?)
    }

    fn project_pin(pin: &PinData) -> Option<Self> {
        let mut message = Self::from_data(*pin.message.value()?.clone());
        message.pinned_at = pin.pinned_at.value().cloned().or(message.pinned_at);
        Some(message)
    }

    /// Decode a page of pin items, retaining the original wrapper and cursor.
    #[must_use]
    pub fn pin_page(value: &Value) -> PinPage {
        let details = PinPageData::deserialize(value).unwrap_or_default();
        let messages = details
            .items
            .value()
            .into_iter()
            .flatten()
            .filter_map(Self::project_pin)
            .collect();
        PinPage { messages, details }
    }

    /// Discord message fields before display formatting.
    #[must_use]
    pub const fn details(&self) -> &MessageData {
        &self.details
    }

    /// Display fields that can use names from the live Discord cache.
    pub fn mention_texts(&mut self) -> impl Iterator<Item = &mut String> {
        std::iter::once(&mut self.content)
            .chain(self.reply_preview.as_mut())
            .chain(self.embeds.iter_mut())
            .chain(self.system_notice.as_mut())
    }

    pub(super) fn excerpt(&self, max_chars: usize) -> String {
        render::truncate(&render::preview_text(&self.details), max_chars)
    }

    /// Short display text for inbox and thread summaries, including non-text messages.
    #[must_use]
    pub fn preview(&self, max_chars: usize) -> String {
        self.author_line(Some(max_chars))
    }
}

#[derive(Serialize, JsonSchema)]
pub struct SearchResult {
    pub total_results: u64,
    pub messages: Vec<Message>,
}

#[derive(Serialize, JsonSchema)]
pub struct PinPage {
    pub messages: Vec<Message>,
    pub details: PinPageData,
}

#[derive(Serialize, JsonSchema)]
pub struct SearchPage {
    #[serde(flatten)]
    pub result: SearchResult,
    pub details: SearchData,
}

impl SearchResult {
    /// Project marked hits and preserve the upstream wrapper and all context
    /// groups. A group without a marked hit can still be read from `details`.
    #[must_use]
    pub fn from_discord(value: &Value) -> SearchPage {
        let details = SearchData::deserialize(value).unwrap_or_default();
        let total_results = details.total_results.value().copied().unwrap_or_default();
        let messages = details
            .messages
            .value()
            .into_iter()
            .flatten()
            .filter_map(|group| {
                group
                    .split_hit()
                    .map(|(hit, _, _)| Message::from_data(hit.clone()))
            })
            .collect();
        SearchPage {
            result: Self {
                total_results,
                messages,
            },
            details,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::wire::{Field, MessageType};
    use super::*;

    const FIXTURE: &str =
        include_str!("../../tests/fixtures/discord/rest/d3a-message-metadata.json");

    fn assert_details_round_trip(fixture: &str) -> Vec<Message> {
        let body: Value = serde_json::from_str(fixture).unwrap();
        let bodies = body
            .as_array()
            .map_or_else(|| std::slice::from_ref(&body), Vec::as_slice);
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
        let pin_notice = Message::from(&json!({
            "type": 6, "author": {"username": "reader"},
            "message_reference": {"message_id": "7"},
        }));
        assert_eq!(
            pin_notice.system_notice.as_deref(),
            Some("reader pinned a message")
        );
        assert!(pin_notice.reply_to.is_none());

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
            include_str!("../../tests/fixtures/discord/rest/message-flags.json"),
            include_str!("../../tests/fixtures/discord/rest/message-unknown-type-flag.json"),
        ] {
            assert_details_round_trip(fixture);
        }
    }

    #[test]
    fn all_documented_message_types_keep_their_number_and_notice() {
        let mut documented = [false; 69];
        for fixture in [
            include_str!("../../tests/fixtures/discord/rest/message-types.json"),
            include_str!("../../tests/fixtures/discord/rest/message-types-local-compatible.json"),
            include_str!("../../tests/fixtures/discord/rest/message-types-retired-compatible.json"),
        ] {
            for message in assert_details_round_trip(fixture) {
                let kind = *message.details.kind.value().unwrap();
                assert!(!matches!(kind, MessageType::Unknown(_)));
                documented[usize::try_from(u64::from(kind)).unwrap()] = true;
                assert_eq!(
                    message.system_notice.is_none(),
                    matches!(kind, MessageType::Default | MessageType::Reply)
                );
                if kind == MessageType::ThreadStarterMessage {
                    assert_eq!(message.content, "Referenced content");
                    assert!(message.reply_to.is_none());
                }
            }
        }
        assert!(documented.into_iter().all(|seen| seen));
    }

    #[test]
    fn message_flags_keep_every_known_and_unknown_bit() {
        let flags = ((1_u64 << 20) - 1) | (1 << 52);
        let message = Message::from(&json!({"flags": flags}));
        assert_eq!(
            serde_json::to_value(message).unwrap()["details"]["flags"],
            flags
        );

        let loading = Message::from(&json!({"flags": 1 << 7}));
        assert_eq!(loading.content, "[Bot response pending]");
    }

    /// Register 1e–1j: every documented attachment, embed, component, poll
    /// and reaction field reaches callers unchanged in `details`, including
    /// ones no captured fixture carries.
    #[test]
    fn every_documented_media_field_reaches_callers() {
        let body = json!({
            "id": "10", "channel_id": "20", "type": 0, "content": "", "timestamp": "2030-01-01T00:00:00+00:00",
            "author": {"id": "1", "username": "a"},
            "attachments": [{
                "id": "30", "filename": "voice.ogg", "uploaded_filename": "rec.ogg", "ephemeral": true,
                "duration_secs": 2.5, "waveform": "AAAA", "flags": 15,
                "clip_created_at": "2030-01-01T00:00:00+00:00", "clip_participant_ids": ["1"],
                "url": "u", "proxy_url": "p", "size": 1
            }],
            "embeds": [{
                "type": "article", "title": "t", "description": "d", "url": "u",
                "footer": {"text": "f", "icon_url": "i", "proxy_icon_url": "pi"},
                "thumbnail": {"url": "tu", "proxy_url": "tp", "height": 1, "width": 2},
                "video": {"url": "vu", "proxy_url": "vp", "height": 3, "width": 4},
                "provider": {"name": "pn", "url": "pu"},
                "author": {"name": "an", "url": "au", "icon_url": "ai", "proxy_icon_url": "api"},
                "fields": [{"name": "n", "value": "v", "inline": true}]
            }],
            "components": [
                {"type": 1, "components": [{"type": 2, "style": 1, "label": "b", "custom_id": "c"}]},
                {"type": 12, "items": [{"media": {"url": "m"}, "description": "md", "spoiler": false}]},
                {"type": 16, "content_inventory_entry": {"id": "e"}},
                {"type": 20, "id": 7}
            ],
            "poll": {
                "question": {"text": "q"},
                "answers": [{"answer_id": 1, "poll_media": {"text": "a", "emoji": {"id": "5", "name": "e"}}}],
                "expiry": "2030-01-02T00:00:00+00:00", "allow_multiselect": false, "layout_type": 1,
                "results": {"is_finalized": true, "answer_counts": [{"id": 1, "count": 3, "me_voted": true}]}
            },
            "reactions": [{
                "emoji": {"id": "6", "name": "x", "animated": true},
                "count": 2, "count_details": {"normal": 1, "burst": 1},
                "me": true, "me_burst": false, "burst_colors": ["#fff"]
            }]
        });
        let serialized = serde_json::to_value(Message::from(&body)).unwrap();
        assert_eq!(serialized["details"], body);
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

        let body = json!({
            "attachments": [{"duration_secs": 1}],
            "soundboard_sounds": [{"volume": 1}],
        });
        assert_eq!(
            serde_json::to_value(Message::from(&body)).unwrap()["details"],
            body
        );
    }

    #[test]
    fn search_and_pin_wrappers_retain_context_and_unknown_reactions() {
        let search: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/discord/rest/search-legacy-context.json"
        ))
        .unwrap();
        let page = SearchResult::from_discord(&search);
        assert_eq!(page.result.messages.len(), 2);
        assert_eq!(serde_json::to_value(&page.details).unwrap(), search);
        assert_eq!(page.result.messages[0].id, search["messages"][0][1]["id"]);

        let pins: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/discord/rest/pins-page.json"
        ))
        .unwrap();
        let page = Message::pin_page(&pins);
        assert_eq!(serde_json::to_value(&page.details).unwrap(), pins);
        assert_eq!(
            page.messages[0].pinned_at.as_deref(),
            pins["items"][0]["pinned_at"].as_str()
        );
        assert!(matches!(page.messages[0].details.reactions, Field::Missing));
    }

    #[test]
    fn structured_schema_handles_recursive_message_data() {
        let schema = serde_json::to_value(schemars::schema_for!(Message)).unwrap();
        assert!(schema["properties"]["details"].is_object());
        let fields = &schema["$defs"]["MessageData"]["properties"];
        assert!(fields["referenced_message"]["anyOf"][0].is_object());
        assert_eq!(fields["metadata"]["anyOf"][1], json!({}));

        let message = json!({"metadata": ["unknown structure"]});
        let output = Message::from(&message);
        assert!(matches!(output.details.metadata, Field::Raw(_)));
        assert_eq!(serde_json::to_value(output).unwrap()["details"], message);
    }

    #[test]
    fn fixture_tokens_and_non_text_previews() {
        let messages = assert_details_round_trip(include_str!(
            "../../tests/fixtures/discord/rest/message-formatting.json"
        ));
        let content = &messages[0].content;
        for visible in [
            "@Reader",
            "/fixture sub",
            ":fixture_spark:",
            "Browse channels",
            "[spoiler]",
            "reader@fixture.invalid",
            "2030-01-01",
        ] {
            assert!(content.contains(visible), "{content}");
        }
        assert!(!content.contains("||hidden||"));

        let messages = assert_details_round_trip(include_str!(
            "../../tests/fixtures/discord/rest/message-components-v2.json"
        ));
        assert!(messages[0].preview(120).contains("Fixture panel"));
        let attachment = Message::from(&json!({
            "attachments": [{"filename": "picture.png"}],
        }));
        assert_eq!(attachment.preview(120), "[Attachment: picture.png]");
        let reply = Message::from(&json!({
            "type": 19,
            "referenced_message": {"author": {"username": "reader", "global_name": "Reader"},
                "content": "Outer text", "message_reference": {"type": 1},
                "message_snapshots": [{"message": {"content": "Forwarded text"}}]},
        }));
        assert_eq!(
            reply.reply_preview.as_deref(),
            Some("Reader (@reader): Forwarded text")
        );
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

    #[test]
    fn inbox_and_reply_previews_include_edits_and_full_text_when_requested() {
        let full_text = "a".repeat(240);
        let referenced = json!({
            "author": {"username": "reader", "global_name": "Reader"},
            "content": full_text,
            "edited_timestamp": "2030-01-01T12:00:00Z",
        });
        let reply = Message::from(&json!({
            "type": 19, "referenced_message": referenced,
        }));
        let full_preview = format!("Reader (@reader) (edited 2030-01-01T12:00:00Z): {full_text}");
        assert_eq!(reply.reply_preview.as_deref(), Some(full_preview.as_str()));
        let inbox = Message::from(&referenced);
        assert_eq!(inbox.author_line(None), full_preview);
        assert!(inbox.author_line(Some(120)).ends_with("..."));

        let attachment = Message::from(&json!({
            "author": {"username": "reader"},
            "attachments": [{"filename": "picture.png"}],
        }));
        assert_eq!(
            attachment.author_line(Some(120)),
            "reader: [Attachment: picture.png]"
        );
    }
}
