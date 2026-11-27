use super::identity::{author, display_name};
use crate::model::wire::{MessageData, MessageType};

pub(super) fn notice(message: &MessageData) -> Option<String> {
    use MessageType::{
        AutoModerationAction, Call, Changelog, ChannelFollowAdd, ChannelIconChange,
        ChannelLinkedToLobby, ChannelNameChange, ChannelPinnedMessage, ChatInputCommand,
        ChatWallpaperRemove, ChatWallpaperSet, ContextMenuCommand, CustomGift, Default, EmojiAdded,
        FriendRequestAccepted, GiftingPrompt, GuildApplicationPremiumSubscription,
        GuildBoostUpsell, GuildDeadchatRevivePrompt, GuildDiscoveryDisqualified,
        GuildDiscoveryGracePeriodFinalWarning, GuildDiscoveryGracePeriodInitialWarning,
        GuildDiscoveryRequalified, GuildGamingStatsPrompt, GuildIncidentAlertModeDisabled,
        GuildIncidentAlertModeEnabled, GuildIncidentReportFalseAlarm, GuildIncidentReportRaid,
        GuildInviteReminder, GuildJoinRequestAcceptNotification,
        GuildJoinRequestRejectNotification, GuildJoinRequestWithdrawnNotification, GuildStream,
        HdStreamingUpgraded, InGameMessageNux, InteractionPremiumUpsell, MediaMentionMessage,
        NitroNotification, Poll, PollResult, PremiumGroupInvite, PremiumGuildSubscription,
        PremiumGuildSubscriptionTier1, PremiumGuildSubscriptionTier2,
        PremiumGuildSubscriptionTier3, PremiumReferral, PrivateChannelIntegrationAdded,
        PrivateChannelIntegrationRemoved, PurchaseNotification, RecipientAdd, RecipientRemove,
        Reply, ReportToModBanUser, ReportToModClosedReport, ReportToModDeletedMessage,
        ReportToModKickUser, ReportToModTimeoutUser, RoleSubscriptionPurchase, StageEnd,
        StageRaiseHand, StageSpeaker, StageStart, StageTopic, ThreadCreated, ThreadStarterMessage,
        Unknown, UserJoin, VoiceHangoutInvite, VoiceSession,
    };

    let kind = *message.kind.value()?;
    let by = author(message);
    let content = message.content.value().map_or("", String::as_str);
    let target = message
        .mentions
        .value()
        .and_then(|users| users.first())
        .and_then(display_name)
        .unwrap_or("a user");
    let named = |label: &str, name: &str| {
        if name.is_empty() {
            label.to_owned()
        } else {
            format!("{label} ({name})")
        }
    };
    let application = message
        .application
        .value()
        .and_then(|app| app.name.value())
        .map_or("", String::as_str);

    Some(match kind {
        Default | Reply | Unknown(_) => return None,
        RecipientAdd => format!("{by} added {target} to the conversation"),
        RecipientRemove
            if message
                .author
                .value()
                .and_then(|user| user.id.value())
                .is_some_and(|id| {
                    message
                        .mentions
                        .value()
                        .and_then(|users| users.first())
                        .and_then(|user| user.id.value())
                        == Some(id)
                }) =>
        {
            format!("{by} left the conversation")
        }
        RecipientRemove => format!("{by} removed {target} from the conversation"),
        Call => call_notice(message),
        ChannelNameChange if content.is_empty() => "Channel name reset".to_owned(),
        ChannelNameChange => named("Channel renamed", content),
        ChannelIconChange => "Channel icon changed".to_owned(),
        ChannelPinnedMessage => format!("{by} pinned a message"),
        UserJoin => format!("{by} joined the server"),
        PremiumGuildSubscription => named("Server boosted", content),
        PremiumGuildSubscriptionTier1 => named("Server boosted to level 1", content),
        PremiumGuildSubscriptionTier2 => named("Server boosted to level 2", content),
        PremiumGuildSubscriptionTier3 => named("Server boosted to level 3", content),
        ChannelFollowAdd => named("Announcement channel followed", content),
        GuildStream => named("Stream started", content),
        GuildDiscoveryDisqualified => "Server removed from Discovery".to_owned(),
        GuildDiscoveryRequalified => "Server eligible for Discovery again".to_owned(),
        GuildDiscoveryGracePeriodInitialWarning => {
            "Server Discovery grace period started".to_owned()
        }
        GuildDiscoveryGracePeriodFinalWarning => {
            "Server Discovery grace period is ending".to_owned()
        }
        ThreadCreated => named("Thread started", content),
        ChatInputCommand | ContextMenuCommand => interaction_notice(message, kind),
        ThreadStarterMessage => "Thread opening post".to_owned(),
        GuildInviteReminder => "Server invite reminder".to_owned(),
        AutoModerationAction => "AutoMod action".to_owned(),
        RoleSubscriptionPurchase => {
            let tier = message
                .role_subscription_data
                .value()
                .and_then(|data| data.tier_name.value());
            named("Server role subscription", tier.map_or("", String::as_str))
        }
        InteractionPremiumUpsell => "App premium offer".to_owned(),
        StageStart => named("Stage started", content),
        StageEnd => named("Stage ended", content),
        StageSpeaker => format!("{by} is speaking on stage"),
        StageRaiseHand => format!("{by} requested to speak"),
        StageTopic => named("Stage topic changed", content),
        GuildApplicationPremiumSubscription => named("App premium subscription", application),
        PrivateChannelIntegrationAdded => named("App added to the conversation", application),
        PrivateChannelIntegrationRemoved => named("App removed from the conversation", application),
        PremiumReferral => "Nitro referral".to_owned(),
        GuildIncidentAlertModeEnabled => named("Server security alerts enabled until", content),
        GuildIncidentAlertModeDisabled => "Server security alerts disabled".to_owned(),
        GuildIncidentReportRaid => "Server raid reported".to_owned(),
        GuildIncidentReportFalseAlarm => "Server incident reported as a false alarm".to_owned(),
        GuildDeadchatRevivePrompt => "Prompt to restart the conversation".to_owned(),
        CustomGift => "Gift sent".to_owned(),
        GuildGamingStatsPrompt => "Server gaming stats".to_owned(),
        Poll => "Poll created".to_owned(),
        PurchaseNotification => {
            let product = message
                .purchase_notification
                .value()
                .and_then(|purchase| purchase.guild_product_purchase.value())
                .and_then(|product| product.product_name.value());
            named(
                "Server product purchased",
                product.map_or("", String::as_str),
            )
        }
        VoiceHangoutInvite => "Voice hangout invite".to_owned(),
        PollResult => "Poll results".to_owned(),
        Changelog => "Discord changelog".to_owned(),
        NitroNotification => "Nitro notification".to_owned(),
        ChannelLinkedToLobby => "Channel linked to a lobby".to_owned(),
        GiftingPrompt => "Gift suggestion".to_owned(),
        InGameMessageNux => "In-game messaging introduction".to_owned(),
        GuildJoinRequestAcceptNotification => named("Server join request accepted", content),
        GuildJoinRequestRejectNotification => named("Server join request rejected", content),
        GuildJoinRequestWithdrawnNotification => named("Server join request withdrawn", content),
        HdStreamingUpgraded => "Stream upgraded to HD".to_owned(),
        ChatWallpaperSet => named("Conversation wallpaper set", content),
        ChatWallpaperRemove => "Conversation wallpaper removed".to_owned(),
        ReportToModDeletedMessage => format!("{by} deleted the reported message"),
        ReportToModTimeoutUser => format!("{by} timed out {target}"),
        ReportToModKickUser => format!("{by} kicked {target}"),
        ReportToModBanUser => format!("{by} banned {target}"),
        ReportToModClosedReport => format!("{by} resolved the report"),
        EmojiAdded => named("New server emoji", content),
        PremiumGroupInvite => "Nitro group invite".to_owned(),
        VoiceSession => format!("{by} started a voice hangout"),
        GuildBoostUpsell => "Server boost offer".to_owned(),
        FriendRequestAccepted => format!("{by} accepted your friend request"),
        MediaMentionMessage => named("Media mention", content),
    })
}

fn call_notice(message: &MessageData) -> String {
    let Some(call) = message.call.value() else {
        return "Call".to_owned();
    };
    if let Some(ended) = call.ended_timestamp.value() {
        return format!("Call ended at {ended}");
    }
    "Call started".to_owned()
}

fn interaction_notice(message: &MessageData, kind: MessageType) -> String {
    let interaction = message.interaction.value();
    let metadata = message.interaction_metadata.value();
    let name = metadata
        .and_then(|metadata| metadata.name.value())
        .or_else(|| interaction.and_then(|interaction| interaction.name.value()));
    let invoked_by = metadata
        .and_then(|metadata| metadata.user.value())
        .or_else(|| interaction.and_then(|interaction| interaction.user.value()))
        .and_then(display_name);
    let label = if kind == MessageType::ChatInputCommand {
        "Slash command"
    } else {
        "Context menu command"
    };
    match (name, invoked_by) {
        (Some(name), Some(user)) => format!("{label} {name} run by {user}"),
        (Some(name), None) => format!("{label} {name}"),
        (None, Some(user)) => format!("{label} run by {user}"),
        (None, None) => label.to_owned(),
    }
}
