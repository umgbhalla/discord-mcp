//! Discord-shaped message data shared by REST, the Gateway and cached reads.
use std::{borrow::Cow, collections::BTreeMap};

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Preserve absent, null and present fields independently. Unexpected wire
/// values survive decoding, even when the rest of the object is understood.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Field<T> {
    #[default]
    #[serde(skip)]
    Missing,
    Null,
    Known(T),
    Raw(Value),
}

impl<T> Field<T> {
    pub(super) const fn is_missing(&self) -> bool {
        matches!(self, Self::Missing)
    }

    #[must_use]
    pub const fn value(&self) -> Option<&T> {
        match self {
            Self::Known(value) => Some(value),
            _ => None,
        }
    }
}

impl<T: JsonSchema> JsonSchema for Field<T> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        Option::<T>::schema_name()
    }

    fn schema_id() -> Cow<'static, str> {
        Option::<T>::schema_id()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        Option::<T>::json_schema(generator)
    }
}

macro_rules! wire_object {
    ($name:ident { $($(#[$attr:meta])* $field:ident: $ty:ty),* $(,)? }) => {
        #[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
        pub struct $name {
            $(
                $(#[$attr])*
                #[serde(default, skip_serializing_if = "Field::is_missing")]
                pub $field: Field<$ty>,
            )*
            #[serde(flatten)]
            pub extra_fields: BTreeMap<String, Value>,
        }
    };
}

macro_rules! wire_number {
    ($name:ident { $($variant:ident = $number:literal,)* }) => {
        #[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
        #[serde(from = "u64", into = "u64")]
        #[schemars(with = "u64")]
        pub enum $name {
            $($variant,)*
            Unknown(u64),
        }

        impl From<u64> for $name {
            fn from(value: u64) -> Self {
                match value {
                    $($number => Self::$variant,)*
                    value => Self::Unknown(value),
                }
            }
        }

        impl From<$name> for u64 {
            fn from(value: $name) -> Self {
                match value {
                    $($name::$variant => $number,)*
                    $name::Unknown(value) => value,
                }
            }
        }
    };
}

mod component;
mod enums;
mod media;
mod page;
pub use component::{Component, ComponentType, Poll};
pub use enums::*;
pub use media::{Attachment, Embed, Emoji, Reaction, Sticker};
pub use page::{PinData, PinPageData, SearchData};

wire_object!(MessageData {
    id: String,
    channel_id: String,
    guild_id: String,
    channel_type: u64,
    lobby_id: String,
    author: MessageUser,
    member: MessageMember,
    content: String,
    timestamp: String,
    edited_timestamp: String,
    tts: bool,
    mention_everyone: bool,
    mentions: Vec<MessageUser>,
    mention_roles: Vec<String>,
    mention_channels: Vec<PartialChannel>,
    attachments: Vec<Attachment>,
    embeds: Vec<Embed>,
    reactions: Vec<Reaction>,
    components: Vec<Component>,
    poll: Poll,
    sticker_items: Vec<Sticker>,
    stickers: Vec<Sticker>,
    pinned: bool,
    webhook_id: String,
    application_id: String,
    application: MessageApplication,
    nonce: Nonce,
    #[serde(rename = "type")]
    kind: MessageType,
    flags: MessageFlags,
    activity: MessageActivity,
    metadata: BTreeMap<String, String>,
    moderation_metadata: BTreeMap<String, String>,
    message_reference: MessageReference,
    referenced_message: Box<MessageData>,
    message_snapshots: Vec<MessageSnapshot>,
    call: MessageCall,
    interaction: MessageInteraction,
    interaction_metadata: InteractionMetadata,
    resolved: MessageResolved,
    thread: PartialChannel,
    position: i64,
    role_subscription_data: RoleSubscription,
    purchase_notification: PurchaseNotification,
    gift_info: GiftInfo,
    changelog_id: String,
    soundboard_sounds: Vec<MessageSound>,
    potions: Vec<MessagePotion>,
    shared_client_theme: SharedClientTheme,
    hit: bool,
    pinned_at: String,
});

wire_object!(MessageSnapshot {
    message: Box<MessageData>,
});

wire_object!(MessageReference {
    #[serde(rename = "type")]
    kind: ReferenceType,
    message_id: String,
    channel_id: String,
    guild_id: String,
    fail_if_not_exists: bool,
});

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum Nonce {
    String(String),
    Integer(i64),
    Unsigned(u64),
}

wire_object!(MessageUser {
    id: String,
    username: String,
    global_name: String,
    discriminator: String,
    avatar: String,
    bot: bool,
    system: bool,
    banner: String,
    banner_color: String,
    accent_color: u64,
    public_flags: u64,
    flags: u64,
    primary_guild: PrimaryGuild,
    clan: PrimaryGuild,
    avatar_decoration_data: AvatarDecoration,
    collectibles: BTreeMap<String, Value>,
    display_name_styles: BTreeMap<String, Value>,
    member: Box<MessageMember>,
});

wire_object!(PrimaryGuild {
    identity_guild_id: String,
    identity_enabled: bool,
    tag: String,
    badge: String,
});

wire_object!(AvatarDecoration {
    asset: String,
    sku_id: String,
    expires_at: u64,
});

wire_object!(MessageMember {
    user_id: String,
    nick: String,
    roles: Vec<String>,
    avatar: String,
    banner: String,
    joined_at: String,
    premium_since: String,
    communication_disabled_until: String,
    flags: u64,
    pending: bool,
    deaf: bool,
    mute: bool,
});

wire_object!(PartialChannel {
    id: String,
    name: String,
    guild_id: String,
    parent_id: String,
    #[serde(rename = "type")]
    kind: u64,
    message_count: u64,
    member_count: u64,
    total_message_sent: u64,
    last_message_id: String,
    thread_metadata: ThreadMetadata,
});

wire_object!(ThreadMetadata {
    archived: bool,
    auto_archive_duration: u64,
    archive_timestamp: String,
    locked: bool,
    invitable: bool,
    create_timestamp: String,
});

wire_object!(MessageApplication {
    id: String,
    name: String,
    description: String,
    icon: String,
    cover_image: String,
    summary: String,
    primary_sku_id: String,
    bot: MessageUser,
    flags: u64,
});

wire_object!(MessageActivity {
    #[serde(rename = "type")]
    kind: ActivityType,
    party_id: String,
    name_override: String,
    icon_override: String,
});

wire_object!(MessageCall {
    participants: Vec<String>,
    ended_timestamp: String,
});

wire_object!(MessageInteraction {
    id: String,
    #[serde(rename = "type")]
    kind: u64,
    name: String,
    user: MessageUser,
    member: MessageMember,
});

wire_object!(InteractionMetadata {
    id: String,
    #[serde(rename = "type")]
    kind: u64,
    user: MessageUser,
    name: String,
    command_type: u64,
    ephemerality_reason: u64,
    authorizing_integration_owners: BTreeMap<String, String>,
    original_response_message_id: String,
    interacted_message_id: String,
    #[serde(rename = "triggering_interaction_metadata")]
    triggering: Box<InteractionMetadata>,
    target_user: MessageUser,
    target_message_id: String,
});

wire_object!(MessageResolved {
    users: BTreeMap<String, MessageUser>,
    members: BTreeMap<String, MessageMember>,
    roles: BTreeMap<String, ResolvedRole>,
    channels: BTreeMap<String, PartialChannel>,
});

wire_object!(ResolvedRole {
    id: String,
    name: String,
    color: u64,
    position: i64,
    permissions: String,
    managed: bool,
    mentionable: bool,
});

wire_object!(RoleSubscription {
    #[serde(rename = "role_subscription_listing_id")]
    listing_id: String,
    tier_name: String,
    total_months_subscribed: u64,
    is_renewal: bool,
});

wire_object!(PurchaseNotification {
    #[serde(rename = "type")]
    kind: u64,
    guild_product_purchase: GuildProductPurchase,
});

wire_object!(GuildProductPurchase {
    listing_id: String,
    product_name: String,
});

wire_object!(GiftInfo {
    emoji: Emoji,
    sound: GiftSound,
});

wire_object!(GiftSound { id: String });

wire_object!(MessageSound {
    sound_id: String,
    name: String,
    volume: f64,
    emoji_id: String,
    emoji_name: String,
    guild_id: String,
    available: bool,
});

wire_object!(MessagePotion {
    used_by: String,
    #[serde(rename = "type")]
    kind: u64,
    emoji: Vec<Emoji>,
    message_emoji: Emoji,
    created_at: String,
});

wire_object!(SharedClientTheme {
    colors: Vec<String>,
    gradient_angle: u64,
    base_mix: u64,
    base_theme: u64,
});
