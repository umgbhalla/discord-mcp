use super::{
    media::{Emoji, Media},
    schema::Field,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

wire_object!(Component {
    #[serde(rename = "type")]
    kind: ComponentType,
    id: u32,
    custom_id: String,
    components: Vec<Component>,
    accessory: Box<Component>,
    label: String,
    emoji: Emoji,
    style: u64,
    disabled: bool,
    url: String,
    sku_id: String,
    placeholder: String,
    options: Vec<SelectOption>,
    default_values: Vec<SelectDefault>,
    min_values: u64,
    max_values: u64,
    channel_types: Vec<u64>,
    content: String,
    media: Media,
    description: String,
    spoiler: bool,
    items: Vec<GalleryItem>,
    file: Media,
    name: String,
    size: u64,
    divider: bool,
    spacing: u64,
    accent_color: u64,
    content_inventory_entry: ContentInventoryEntry,
    checkpoint_data: CheckpointData,
});

wire_number!(ComponentType {
    ActionRow = 1,
    Button = 2,
    StringSelect = 3,
    TextInput = 4,
    UserSelect = 5,
    RoleSelect = 6,
    MentionableSelect = 7,
    ChannelSelect = 8,
    Section = 9,
    TextDisplay = 10,
    Thumbnail = 11,
    MediaGallery = 12,
    File = 13,
    Separator = 14,
    ContentInventoryEntry = 16,
    Container = 17,
    Label = 18,
    FileUpload = 19,
    CheckpointCard = 20,
});

wire_object!(SelectOption {
    label: String,
    value: String,
    description: String,
    emoji: Emoji,
    default: bool,
});

wire_object!(SelectDefault {
    id: String,
    #[serde(rename = "type")]
    kind: String,
});

wire_object!(GalleryItem {
    media: Media,
    description: String,
    spoiler: bool,
});

wire_object!(ContentInventoryEntry {
    id: String,
    author_id: String,
    author_type: u64,
    content_type: u64,
    traits: Vec<InventoryTrait>,
    extra: BTreeMap<String, Value>,
    participants: Vec<String>,
    started_at: String,
    ended_at: String,
    signature: InventorySignature,
});

wire_object!(InventoryTrait {
    #[serde(rename = "type")]
    kind: u64,
    duration_seconds: u64,
});

wire_object!(InventorySignature {
    kid: String,
    signature: String,
    version: u64,
});

wire_object!(CheckpointData {
    version: u64,
    card_id: u64,
    power_level: f64,
    power_level_percentile: f64,
    num_messages_sent: u64,
    total_voice_minutes: f64,
    num_emojis_sent: u64,
    top_guild: CheckpointGuild,
    top_emoji: CheckpointEmoji,
    top_game: CheckpointGame,
});

wire_object!(CheckpointGuild {
    guild_id: String,
    guild_name: String,
    guild_icon: String,
});

wire_object!(CheckpointEmoji {
    emoji_id: String,
    emoji_name: String,
});

wire_object!(CheckpointGame {
    application_id: String,
    application_name: String,
    application_image_id: String,
});

wire_object!(Poll {
    question: PollMedia,
    answers: Vec<PollAnswer>,
    expiry: String,
    allow_multiselect: bool,
    layout_type: PollLayout,
    results: PollResults,
});

wire_object!(PollMedia {
    text: String,
    emoji: Emoji,
    image: Media,
});

wire_object!(PollAnswer {
    answer_id: u64,
    poll_media: PollMedia,
});

wire_object!(PollResults {
    is_finalized: bool,
    answer_counts: Vec<PollAnswerCount>,
});

wire_object!(PollAnswerCount {
    id: u64,
    count: u64,
    me_voted: bool,
});

wire_number!(PollLayout {
    Default = 1,
    ImageOnlyAnswers = 2,
});
