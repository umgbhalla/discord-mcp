use crate::model::wire::{MessageData, MessageUser};

pub(in crate::model) fn author(message: &MessageData) -> String {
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

pub(super) fn display_name(user: &MessageUser) -> Option<&str> {
    user.member
        .value()
        .and_then(|member| member.nick.value())
        .or_else(|| user.global_name.value())
        .or_else(|| user.username.value())
        .map(String::as_str)
}
