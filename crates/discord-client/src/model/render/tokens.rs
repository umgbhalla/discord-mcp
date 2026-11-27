use super::identity::display_name;
use crate::model::wire::MessageData;
use crate::snowflake::rfc3339;

pub(super) fn render(text: &str, message: &MessageData) -> String {
    let mut rendered = String::with_capacity(text.len());
    let mut input = text;
    let mut code_fence = 0;
    while let Some(at) = input.find(['<', '`', '|', '\\']) {
        rendered.push_str(&input[..at]);
        input = &input[at..];

        if input.starts_with('\\') {
            let end = input
                .char_indices()
                .nth(2)
                .map_or(input.len(), |(end, _)| end);
            rendered.push_str(&input[..end]);
            input = &input[end..];
            continue;
        }
        if input.starts_with('`') {
            let width = input.bytes().take_while(|&byte| byte == b'`').count();
            if code_fence == 0 {
                code_fence = width;
            } else if code_fence == width {
                code_fence = 0;
            }
            rendered.push_str(&input[..width]);
            input = &input[width..];
            continue;
        }
        if code_fence == 0 {
            if let Some(spoiler) = input.strip_prefix("||")
                && let Some(end) = spoiler_end(spoiler)
            {
                rendered.push_str("[spoiler]");
                input = &spoiler[end + 2..];
                continue;
            }
            if input.starts_with('<')
                && let Some(end) = input[1..].find(['<', '>', '\n']).map(|end| end + 1)
                && input.as_bytes()[end] == b'>'
                && let Some(label) = angle(&input[1..end], message)
            {
                rendered.push_str(&label);
                input = &input[end + 1..];
                continue;
            }
        }
        rendered.push(char::from(input.as_bytes()[0]));
        input = &input[1..];
    }
    rendered.push_str(input);
    rendered
}

fn spoiler_end(text: &str) -> Option<usize> {
    let mut escaped = false;
    for (index, byte) in text.bytes().enumerate() {
        if escaped {
            escaped = false;
        } else if byte == b'\\' {
            escaped = true;
        } else if byte == b'|' && text.as_bytes().get(index + 1) == Some(&b'|') {
            return Some(index);
        }
    }
    None
}

fn angle(token: &str, message: &MessageData) -> Option<String> {
    if let Some(id) = token.strip_prefix("@&").filter(|id| snowflake(id)) {
        return role(id, message);
    }
    if let Some(id) = token.strip_prefix('@').filter(|id| !id.contains('&')) {
        return user(id.strip_prefix('!').unwrap_or(id), message);
    }
    if let Some(id) = token.strip_prefix('#').filter(|id| snowflake(id)) {
        return channel(id, message);
    }
    if let Some(command) = token.strip_prefix('/') {
        let (name, id) = command.rsplit_once(':')?;
        return (!name.is_empty() && snowflake(id)).then(|| format!("/{name}"));
    }
    if let Some(emoji) = token.strip_prefix(':').or_else(|| token.strip_prefix("a:")) {
        let (name, id) = emoji.split_once(':')?;
        return (!name.is_empty() && snowflake(id)).then(|| format!(":{name}:"));
    }
    if let Some(timestamp) = token.strip_prefix("t:") {
        return render_timestamp(timestamp);
    }
    if let Some(destination) = token.strip_prefix("id:") {
        return navigation(destination);
    }
    contact(token)
}

fn user(id: &str, message: &MessageData) -> Option<String> {
    let mentioned = message.mentions.value().and_then(|users| {
        users
            .iter()
            .find(|user| user.id.value().is_some_and(|current| current == id))
    });
    let resolved = message.resolved.value();
    let user = mentioned.or_else(|| resolved?.users.value()?.get(id))?;
    let nickname = resolved.and_then(|resolved| resolved.members.value()?.get(id)?.nick.value());
    let name = nickname
        .map(String::as_str)
        .or_else(|| display_name(user))?;
    Some(format!("@{name}"))
}

fn role(id: &str, message: &MessageData) -> Option<String> {
    if message
        .guild_id
        .value()
        .is_some_and(|guild_id| guild_id == id)
    {
        return Some("@everyone".to_owned());
    }
    let name = message
        .resolved
        .value()?
        .roles
        .value()?
        .get(id)?
        .name
        .value()?;
    Some(format!("@{}", name.trim_start_matches('@')))
}

fn channel(id: &str, message: &MessageData) -> Option<String> {
    let mentioned = message.mention_channels.value().and_then(|channels| {
        channels
            .iter()
            .find(|channel| channel.id.value().is_some_and(|current| current == id))
    });
    let channel = mentioned.or_else(|| message.resolved.value()?.channels.value()?.get(id))?;
    let name = channel.name.value()?.trim_start_matches('#');
    Some(format!("#{name}"))
}

fn render_timestamp(input: &str) -> Option<String> {
    let (seconds, style) = input.split_once(':').unwrap_or((input, "f"));
    let seconds = seconds.parse::<i64>().ok()?;
    let date_time = rfc3339(seconds.checked_mul(1_000)?);
    let (date, time) = date_time.split_once('T')?;
    let time = time.strip_suffix('Z')?;
    match style {
        "t" => time.get(..5).map(|time| format!("{time} UTC")),
        "T" => Some(format!("{time} UTC")),
        "d" | "D" => Some(date.to_owned()),
        "f" | "F" | "s" | "S" => Some(format!("{date} {time} UTC")),
        "R" => Some(format!("{date} {time} UTC (relative timestamp)")),
        _ => None,
    }
}

fn navigation(destination: &str) -> Option<String> {
    let label = match destination {
        "customize" => "Customize server",
        "browse" => "Browse channels",
        "guide" | "home" => "Server guide",
        "linked-roles" => "Linked roles",
        _ => {
            let role = destination
                .strip_prefix("linked-roles:")
                .filter(|id| snowflake(id))?;
            return Some(format!("Linked roles (role {role})"));
        }
    };
    Some(label.to_owned())
}

fn contact(token: &str) -> Option<String> {
    let phone = token
        .strip_prefix("tel:")
        .or_else(|| token.strip_prefix("sms:"))
        .unwrap_or(token);
    if phone.strip_prefix('+').is_some_and(snowflake) {
        return Some(phone.to_owned());
    }
    let email = token.strip_prefix("mailto:").unwrap_or(token);
    let (address, headers) = email.split_once('?').unwrap_or((email, ""));
    let (user, domain) = address.split_once('@')?;
    (!user.is_empty()
        && user
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".!#$%&'*+-=?^_{|}~".contains(&byte))
        && domain.contains('.')
        && !domain.contains('@')
        && !address.contains(char::is_whitespace))
    .then(|| {
        if headers.is_empty() {
            address.to_owned()
        } else {
            format!("{address} ({headers})")
        }
    })
}

fn snowflake(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())
}
