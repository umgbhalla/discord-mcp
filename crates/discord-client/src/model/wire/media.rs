use super::{
    identity::{MessageApplication, MessageUser},
    schema::Field,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};
use std::collections::BTreeMap;

wire_object!(Attachment {
    id: String,
    filename: String,
    title: String,
    uploaded_filename: String,
    description: String,
    content_type: String,
    size: u64,
    url: String,
    proxy_url: String,
    height: u64,
    width: u64,
    placeholder: String,
    placeholder_version: u64,
    content_scan_version: u64,
    content_scan_metadata: ScanMetadata,
    ephemeral: bool,
    duration_secs: Number,
    waveform: String,
    flags: u64,
    is_clip: bool,
    is_thumbnail: bool,
    is_remix: bool,
    is_spoiler: bool,
    clip_created_at: String,
    clip_participant_ids: Vec<String>,
    clip_participants: Vec<MessageUser>,
    application_id: String,
    application: MessageApplication,
});

impl Attachment {
    pub(in crate::model) fn cdn_url(&self) -> Option<&str> {
        self.url.value().map(String::as_str)
    }

    pub(in crate::model) fn display_name(&self) -> Option<&str> {
        self.title
            .value()
            .or_else(|| self.filename.value())
            .map(String::as_str)
    }

    /// The CDN signature expiry, in Unix seconds, when Discord supplies it.
    #[must_use]
    pub fn expires_at(&self) -> Option<u64> {
        [self.url.value(), self.proxy_url.value()]
            .into_iter()
            .flatten()
            .filter_map(|url| attachment_expiry(url))
            .min()
    }

    #[must_use]
    pub fn is_spoiler(&self) -> bool {
        self.is_spoiler.value() == Some(&true)
            || self
                .flags
                .value()
                .is_some_and(|flags| flags & (1 << 3) != 0)
            || self
                .filename
                .value()
                .is_some_and(|name| name.starts_with("SPOILER_"))
    }
}

fn attachment_expiry(url: &str) -> Option<u64> {
    let (_, query) = url.split_once('?')?;
    query
        .split('#')
        .next()?
        .split('&')
        .find_map(|pair| pair.strip_prefix("ex="))
        .and_then(|hex| u64::from_str_radix(hex, 16).ok())
}

wire_object!(Embed {
    #[serde(rename = "type")]
    kind: EmbedType,
    title: String,
    description: String,
    url: String,
    timestamp: String,
    color: u64,
    footer: EmbedFooter,
    image: Media,
    thumbnail: Media,
    video: Media,
    provider: EmbedProvider,
    author: EmbedAuthor,
    fields: Vec<EmbedField>,
    reference_id: String,
    content_scan_version: u64,
    flags: u64,
});

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(untagged)]
#[schemars(with = "String")]
pub enum EmbedType {
    Known(KnownEmbedType),
    Unknown(String),
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum KnownEmbedType {
    Rich,
    Image,
    Video,
    Gifv,
    Article,
    Link,
    AutoModerationMessage,
    AutoModerationNotification,
    PollResult,
    Gift,
    PostPreview,
    SafetyPolicyNotice,
    SafetySystemNotification,
    AgeVerificationSystemNotification,
    ApplicationNews,
}

wire_object!(EmbedFooter {
    text: String,
    icon_url: String,
    proxy_icon_url: String,
});

wire_object!(Media {
    url: String,
    proxy_url: String,
    attachment_id: String,
    height: u64,
    width: u64,
    description: String,
    content_type: String,
    flags: u64,
    placeholder: String,
    placeholder_version: u64,
    content_scan_metadata: ScanMetadata,
});

wire_object!(ScanMetadata {
    flags: u64,
    version: u64,
});

wire_object!(EmbedProvider {
    name: String,
    url: String,
});

wire_object!(EmbedAuthor {
    name: String,
    url: String,
    icon_url: String,
    proxy_icon_url: String,
});

wire_object!(EmbedField {
    name: String,
    value: String,
    inline: bool,
});

wire_object!(Reaction {
    emoji: Emoji,
    count: u64,
    count_details: ReactionCounts,
    me: bool,
    me_burst: bool,
    burst_colors: Vec<String>,
});

wire_object!(ReactionCounts {
    normal: u64,
    burst: u64,
});

wire_object!(Emoji {
    id: String,
    name: String,
    animated: bool,
});

wire_object!(Sticker {
    id: String,
    name: String,
    format_type: StickerFormat,
    #[serde(rename = "type")]
    kind: StickerType,
    description: String,
    available: bool,
    asset: String,
    tags: String,
    pack_id: String,
    guild_id: String,
    user: MessageUser,
    sort_value: u64,
});

wire_number!(StickerFormat {
    Png = 1,
    Apng = 2,
    Lottie = 3,
    Gif = 4,
});

wire_number!(StickerType {
    Standard = 1,
    Guild = 2,
});
