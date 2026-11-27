use super::identity::{author, display_name};
use crate::model::wire::{MessageData, MessageType};

pub(super) fn notice(message: &MessageData) -> Option<String> {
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
        MessageType::Default | MessageType::Reply | MessageType::Unknown(_) => return None,
        MessageType::RecipientAdd => format!("{by} added {target} to the conversation"),
        MessageType::RecipientRemove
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
        MessageType::RecipientRemove => format!("{by} removed {target} from the conversation"),
        MessageType::Call => call_notice(message),
        MessageType::ChannelNameChange if content.is_empty() => "Channel name reset".to_owned(),
        MessageType::ChannelNameChange => named("Channel renamed", content),
        MessageType::ChannelIconChange => "Channel icon changed".to_owned(),
        MessageType::ChannelPinnedMessage => format!("{by} pinned a message"),
        MessageType::UserJoin => format!("{by} joined the server"),
        MessageType::PremiumGuildSubscription => named("Server boosted", content),
        MessageType::PremiumGuildSubscriptionTier1 => named("Server boosted to level 1", content),
        MessageType::PremiumGuildSubscriptionTier2 => named("Server boosted to level 2", content),
        MessageType::PremiumGuildSubscriptionTier3 => named("Server boosted to level 3", content),
        MessageType::ChannelFollowAdd => named("Announcement channel followed", content),
        MessageType::GuildStream => named("Stream started", content),
        MessageType::GuildDiscoveryDisqualified => "Server removed from Discovery".to_owned(),
        MessageType::GuildDiscoveryRequalified => "Server eligible for Discovery again".to_owned(),
        MessageType::GuildDiscoveryGracePeriodInitialWarning => {
            "Server Discovery grace period started".to_owned()
        }
        MessageType::GuildDiscoveryGracePeriodFinalWarning => {
            "Server Discovery grace period is ending".to_owned()
        }
        MessageType::ThreadCreated => named("Thread started", content),
        MessageType::ChatInputCommand | MessageType::ContextMenuCommand => {
            interaction_notice(message, kind)
        }
        MessageType::ThreadStarterMessage => "Thread opening post".to_owned(),
        MessageType::GuildInviteReminder => "Server invite reminder".to_owned(),
        MessageType::AutoModerationAction => "AutoMod action".to_owned(),
        MessageType::RoleSubscriptionPurchase => {
            let tier = message
                .role_subscription_data
                .value()
                .and_then(|data| data.tier_name.value());
            named("Server role subscription", tier.map_or("", String::as_str))
        }
        MessageType::InteractionPremiumUpsell => "App premium offer".to_owned(),
        MessageType::StageStart => named("Stage started", content),
        MessageType::StageEnd => named("Stage ended", content),
        MessageType::StageSpeaker => format!("{by} is speaking on stage"),
        MessageType::StageRaiseHand => format!("{by} requested to speak"),
        MessageType::StageTopic => named("Stage topic changed", content),
        MessageType::GuildApplicationPremiumSubscription => {
            named("App premium subscription", application)
        }
        MessageType::PrivateChannelIntegrationAdded => {
            named("App added to the conversation", application)
        }
        MessageType::PrivateChannelIntegrationRemoved => {
            named("App removed from the conversation", application)
        }
        MessageType::PremiumReferral => "Nitro referral".to_owned(),
        MessageType::GuildIncidentAlertModeEnabled => {
            named("Server security alerts enabled until", content)
        }
        MessageType::GuildIncidentAlertModeDisabled => "Server security alerts disabled".to_owned(),
        MessageType::GuildIncidentReportRaid => "Server raid reported".to_owned(),
        MessageType::GuildIncidentReportFalseAlarm => {
            "Server incident reported as a false alarm".to_owned()
        }
        MessageType::GuildDeadchatRevivePrompt => "Prompt to restart the conversation".to_owned(),
        MessageType::CustomGift => "Gift sent".to_owned(),
        MessageType::GuildGamingStatsPrompt => "Server gaming stats".to_owned(),
        MessageType::Poll => "Poll created".to_owned(),
        MessageType::PurchaseNotification => {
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
        MessageType::VoiceHangoutInvite => "Voice hangout invite".to_owned(),
        MessageType::PollResult => "Poll results".to_owned(),
        MessageType::Changelog => "Discord changelog".to_owned(),
        MessageType::NitroNotification => "Nitro notification".to_owned(),
        MessageType::ChannelLinkedToLobby => "Channel linked to a lobby".to_owned(),
        MessageType::GiftingPrompt => "Gift suggestion".to_owned(),
        MessageType::InGameMessageNux => "In-game messaging introduction".to_owned(),
        MessageType::GuildJoinRequestAcceptNotification => {
            named("Server join request accepted", content)
        }
        MessageType::GuildJoinRequestRejectNotification => {
            named("Server join request rejected", content)
        }
        MessageType::GuildJoinRequestWithdrawnNotification => {
            named("Server join request withdrawn", content)
        }
        MessageType::HdStreamingUpgraded => "Stream upgraded to HD".to_owned(),
        MessageType::ChatWallpaperSet => named("Conversation wallpaper set", content),
        MessageType::ChatWallpaperRemove => "Conversation wallpaper removed".to_owned(),
        MessageType::ReportToModDeletedMessage => format!("{by} deleted the reported message"),
        MessageType::ReportToModTimeoutUser => format!("{by} timed out {target}"),
        MessageType::ReportToModKickUser => format!("{by} kicked {target}"),
        MessageType::ReportToModBanUser => format!("{by} banned {target}"),
        MessageType::ReportToModClosedReport => format!("{by} resolved the report"),
        MessageType::EmojiAdded => named("New server emoji", content),
        MessageType::PremiumGroupInvite => "Nitro group invite".to_owned(),
        MessageType::VoiceSession => format!("{by} started a voice hangout"),
        MessageType::GuildBoostUpsell => "Server boost offer".to_owned(),
        MessageType::FriendRequestAccepted => format!("{by} accepted your friend request"),
        MessageType::MediaMentionMessage => named("Media mention", content),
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
