use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

use super::{
    component::{Component, Poll},
    enums::{ActivityType, MessageFlags, MessageType, ReferenceType},
    identity::{MessageApplication, MessageMember, MessageUser, PartialChannel},
    media::{Attachment, Embed, Emoji, Reaction, Sticker},
    schema::Field,
};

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
    volume: Number,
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
