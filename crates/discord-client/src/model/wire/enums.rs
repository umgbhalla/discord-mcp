use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

wire_number!(MessageType {
    Default = 0,
    RecipientAdd = 1,
    RecipientRemove = 2,
    Call = 3,
    ChannelNameChange = 4,
    ChannelIconChange = 5,
    ChannelPinnedMessage = 6,
    UserJoin = 7,
    PremiumGuildSubscription = 8,
    PremiumGuildSubscriptionTier1 = 9,
    PremiumGuildSubscriptionTier2 = 10,
    PremiumGuildSubscriptionTier3 = 11,
    ChannelFollowAdd = 12,
    GuildStream = 13,
    GuildDiscoveryDisqualified = 14,
    GuildDiscoveryRequalified = 15,
    GuildDiscoveryGracePeriodInitialWarning = 16,
    GuildDiscoveryGracePeriodFinalWarning = 17,
    ThreadCreated = 18,
    Reply = 19,
    ChatInputCommand = 20,
    ThreadStarterMessage = 21,
    GuildInviteReminder = 22,
    ContextMenuCommand = 23,
    AutoModerationAction = 24,
    RoleSubscriptionPurchase = 25,
    InteractionPremiumUpsell = 26,
    StageStart = 27,
    StageEnd = 28,
    StageSpeaker = 29,
    StageRaiseHand = 30,
    StageTopic = 31,
    GuildApplicationPremiumSubscription = 32,
    PrivateChannelIntegrationAdded = 33,
    PrivateChannelIntegrationRemoved = 34,
    PremiumReferral = 35,
    GuildIncidentAlertModeEnabled = 36,
    GuildIncidentAlertModeDisabled = 37,
    GuildIncidentReportRaid = 38,
    GuildIncidentReportFalseAlarm = 39,
    GuildDeadchatRevivePrompt = 40,
    CustomGift = 41,
    GuildGamingStatsPrompt = 42,
    Poll = 43,
    PurchaseNotification = 44,
    VoiceHangoutInvite = 45,
    PollResult = 46,
    Changelog = 47,
    NitroNotification = 48,
    ChannelLinkedToLobby = 49,
    GiftingPrompt = 50,
    InGameMessageNux = 51,
    GuildJoinRequestAcceptNotification = 52,
    GuildJoinRequestRejectNotification = 53,
    GuildJoinRequestWithdrawnNotification = 54,
    HdStreamingUpgraded = 55,
    ChatWallpaperSet = 56,
    ChatWallpaperRemove = 57,
    ReportToModDeletedMessage = 58,
    ReportToModTimeoutUser = 59,
    ReportToModKickUser = 60,
    ReportToModBanUser = 61,
    ReportToModClosedReport = 62,
    EmojiAdded = 63,
    PremiumGroupInvite = 64,
    VoiceSession = 65,
    GuildBoostUpsell = 66,
    FriendRequestAccepted = 67,
    MediaMentionMessage = 68,
});

wire_number!(ReferenceType {
    Default = 0,
    Forward = 1,
});

wire_number!(ActivityType {
    Join = 1,
    Spectate = 2,
    Listen = 3,
    Watch = 4,
    JoinRequest = 5,
});

/// All upstream bits, including bits this client does not yet recognize.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(transparent)]
pub struct MessageFlags(pub u64);

impl MessageFlags {
    pub const CROSSPOSTED: Self = Self(1 << 0);
    pub const IS_CROSSPOST: Self = Self(1 << 1);
    pub const SUPPRESS_EMBEDS: Self = Self(1 << 2);
    pub const SOURCE_MESSAGE_DELETED: Self = Self(1 << 3);
    pub const URGENT: Self = Self(1 << 4);
    pub const HAS_THREAD: Self = Self(1 << 5);
    pub const EPHEMERAL: Self = Self(1 << 6);
    pub const LOADING: Self = Self(1 << 7);
    pub const FAILED_TO_MENTION_SOME_ROLES_IN_THREAD: Self = Self(1 << 8);
    pub const GUILD_FEED_HIDDEN: Self = Self(1 << 9);
    pub const SHOULD_SHOW_LINK_NOT_DISCORD_WARNING: Self = Self(1 << 10);
    pub const SUPPRESS_NOTIFICATIONS: Self = Self(1 << 12);
    pub const IS_VOICE_MESSAGE: Self = Self(1 << 13);
    pub const HAS_SNAPSHOT: Self = Self(1 << 14);
    pub const IS_COMPONENTS_V2: Self = Self(1 << 15);
    pub const SENT_BY_SOCIAL_LAYER_INTEGRATION: Self = Self(1 << 16);
    pub const HIDDEN_SUSPENDED_USER: Self = Self(1 << 17);
    pub const IS_FIRST_BOOSTER: Self = Self(1 << 18);
    pub const IS_GUILD_OFFICIAL: Self = Self(1 << 19);

    #[must_use]
    pub const fn contains(self, flags: Self) -> bool {
        self.0 & flags.0 == flags.0
    }
}
