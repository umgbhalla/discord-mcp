use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::schema::Field;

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
