use super::wire::{
    Component, ComponentType, Embed, MessageData, MessageFlags, MessageType, MessageUser,
    ReferenceType,
};
use std::fmt::Write;

mod system;
mod tokens;

pub(super) fn author(message: &MessageData) -> String {
    let member_nick = message
        .member
        .value()
        .and_then(|member| member.nick.value());
    let username = message
        .author
        .value()
        .and_then(|user| user.username.value());
    let name = member_nick.or_else(|| message.author.value()?.global_name.value());
    match (name, username) {
        (Some(name), Some(username)) => format!("{name} (@{username})"),
        (name, username) => name.or(username).cloned().unwrap_or_default(),
    }
}

pub(super) fn forward_snapshot(message: &MessageData) -> Option<&MessageData> {
    message
        .message_snapshots
        .value()?
        .iter()
        .find_map(|snapshot| snapshot.message.value().map(Box::as_ref))
}

pub(super) fn is_forward(message: &MessageData) -> bool {
    let reference = message
        .message_reference
        .value()
        .and_then(|reference| reference.kind.value());
    match reference {
        Some(kind) => *kind == ReferenceType::Forward,
        None => {
            message
                .flags
                .value()
                .is_some_and(|flags| flags.contains(MessageFlags::HAS_SNAPSHOT))
                || forward_snapshot(message).is_some()
        }
    }
}

pub(super) fn is_reply(message: &MessageData, forwarded: bool) -> bool {
    !forwarded
        && !message
            .flags
            .value()
            .is_some_and(|flags| flags.contains(MessageFlags::IS_CROSSPOST))
        && match message.kind.value() {
            Some(MessageType::Reply | MessageType::ContextMenuCommand) => true,
            None => message.kind.is_missing(),
            _ => false,
        }
}

pub(super) fn display_text(message: &MessageData) -> String {
    let raw_text = message.content.value().map_or("", String::as_str);
    let mut rendered = tokens::render(raw_text, message);
    if let Some(components) = message.components.value() {
        component_text(components, message, &mut rendered);
    }
    if rendered.is_empty()
        && let Some(text) = message
            .poll
            .value()
            .and_then(|poll| poll.question.value())
            .and_then(|question| question.text.value())
    {
        return tokens::render(text, message);
    }
    rendered
}

fn component_text(components: &[Component], message: &MessageData, output: &mut String) {
    for component in components {
        if component.kind.value() == Some(&ComponentType::TextDisplay)
            && let Some(text) = component.content.value()
            && !text.is_empty()
        {
            if !output.is_empty() {
                output.push('\n');
            }
            output.push_str(&tokens::render(text, message));
        }
        if let Some(children) = component.components.value() {
            component_text(children, message, output);
        }
    }
}

pub(super) fn embed_summary(embed: &Embed, message: &MessageData) -> Option<String> {
    let parts = [embed.title.value(), embed.description.value()]
        .into_iter()
        .flatten()
        .map(|text| tokens::render(text, message))
        .collect::<Vec<_>>();
    (!parts.is_empty()).then(|| parts.join(": "))
}

pub(super) fn preview_text(message: &MessageData) -> String {
    let text = display_text(message);
    if !text.is_empty() {
        return text;
    }
    if let Some(snapshot) = is_forward(message)
        .then(|| forward_snapshot(message))
        .flatten()
    {
        let text = preview_text(snapshot);
        if !text.is_empty() {
            return text;
        }
    }
    let stickers = message
        .sticker_items
        .value()
        .filter(|items| !items.is_empty())
        .or_else(|| message.stickers.value());
    if let Some(stickers) = stickers {
        let names: Vec<&str> = stickers
            .iter()
            .filter_map(|sticker| sticker.name.value().map(String::as_str))
            .collect();
        if !names.is_empty() {
            return format!("[Sticker: {}]", names.join(", "));
        }
    }
    if let Some(embeds) = message.embeds.value()
        && let Some(embed) = embeds.first()
    {
        return embed_summary(embed, message)
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| "[Embed]".to_owned());
    }
    if let Some(attachments) = message.attachments.value()
        && let Some(attachment) = attachments.first()
    {
        return attachment
            .title
            .value()
            .or_else(|| attachment.filename.value())
            .map_or_else(
                || "[Attachment]".to_owned(),
                |name| format!("[Attachment: {name}]"),
            );
    }
    if message
        .components
        .value()
        .is_some_and(|components| !components.is_empty())
    {
        return "[Components]".to_owned();
    }
    if message.poll.value().is_some() {
        return "[Poll]".to_owned();
    }
    system::notice(message).unwrap_or_default()
}

pub(super) fn preview(message: &MessageData, max_chars: usize) -> String {
    let text = truncate(&preview_text(message), max_chars);
    let mut name = author(message);
    if let Some(edited) = message.edited_timestamp.value() {
        let _ = write!(name, " (edited {edited})");
    }
    match (name.is_empty(), text.is_empty()) {
        (true, _) => text,
        (_, true) => name,
        _ => format!("{name}: {text}"),
    }
}

pub(super) fn system_notice(message: &MessageData) -> Option<String> {
    system::notice(message)
}

fn display_name(user: &MessageUser) -> Option<&str> {
    user.member
        .value()
        .and_then(|member| member.nick.value())
        .or_else(|| user.global_name.value())
        .or_else(|| user.username.value())
        .map(String::as_str)
}

/// Keep an unresolved Discord token intact so a caller can name it later.
pub(super) fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut cut = text
        .char_indices()
        .nth(max_chars.saturating_sub(3))
        .map_or(0, |(at, _)| at);
    if let Some(start) = text[..cut].rfind('<')
        && !text[start..cut].contains('>')
        && text[start..].contains('>')
    {
        cut = start;
    }
    format!("{}{}", &text[..cut], &"..."[..max_chars.min(3)])
}
