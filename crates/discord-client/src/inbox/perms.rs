//! Effective channel permissions of the account, computed the way Discord
//! does: guild base permissions from @everyone and the member's roles, then
//! channel overwrites for @everyone, the member's roles and the member.
//! <https://discord.com/developers/docs/topics/permissions#permission-overwrites>

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::json::ValueExt;

pub const ADMINISTRATOR: u64 = 1 << 3;
pub const VIEW_CHANNEL: u64 = 1 << 10;
pub const SEND_MESSAGES: u64 = 1 << 11;
pub const READ_MESSAGE_HISTORY: u64 = 1 << 16;
pub const CONNECT: u64 = 1 << 20;
pub const MANAGE_THREADS: u64 = 1 << 34;
pub const SEND_MESSAGES_IN_THREADS: u64 = 1 << 38;
const ALL: u64 = u64::MAX;

/// Overwrite type of a role; 1 is a member.
const ROLE: u64 = 0;

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Overwrite {
    id: String,
    member: bool,
    allow: u64,
    deny: u64,
}

impl Overwrite {
    pub(super) fn unknown_role_deny(&self, guild: &str) -> bool {
        !self.member
            && self.id != guild
            && self.deny & (VIEW_CHANNEL | READ_MESSAGE_HISTORY | CONNECT) != 0
    }

    pub fn parse_all(channel: &Value) -> Vec<Self> {
        channel["permission_overwrites"]
            .items()
            .map(|o| Self {
                id: o["id"].string(),
                member: o["type"].as_u64().unwrap_or(ROLE) != ROLE,
                allow: bits(&o["allow"]),
                deny: bits(&o["deny"]),
            })
            .collect()
    }
}

/// Permission bitfields arrive as decimal strings (numbers in old payloads).
pub fn bits(value: &Value) -> u64 {
    value
        .as_str()
        .and_then(|s| s.parse().ok())
        .or_else(|| value.as_u64())
        .unwrap_or(0)
}

/// Guild-level permissions: all for the owner or an administrator, else
/// @everyone (role ID = guild ID) combined with the member's roles.
pub fn base(
    guild_id: &str,
    owner_id: &str,
    me: &str,
    roles: &HashMap<String, u64>,
    my_roles: &HashSet<String>,
) -> u64 {
    if !owner_id.is_empty() && owner_id == me {
        return ALL;
    }
    let p = roles
        .iter()
        .filter(|(id, _)| id.as_str() == guild_id || my_roles.contains(id.as_str()))
        .fold(0, |p, (_, bits)| p | bits);
    if p & ADMINISTRATOR == 0 { p } else { ALL }
}

/// Channel permissions from the guild base; 0 without `VIEW_CHANNEL`.
pub fn in_channel(
    base: u64,
    overwrites: &[Overwrite],
    guild_id: &str,
    me: &str,
    my_roles: &HashSet<String>,
) -> u64 {
    if base & ADMINISTRATOR != 0 {
        return ALL;
    }
    let mut p = base;
    if let Some(everyone) = overwrites.iter().find(|o| !o.member && o.id == guild_id) {
        p = (p & !everyone.deny) | everyone.allow;
    }
    let (allow, deny) = overwrites
        .iter()
        .filter(|o| !o.member && my_roles.contains(&o.id))
        .fold((0, 0), |(a, d), o| (a | o.allow, d | o.deny));
    p = (p & !deny) | allow;
    if let Some(member) = overwrites.iter().find(|o| o.member && o.id == me) {
        p = (p & !member.deny) | member.allow;
    }
    if p & VIEW_CHANNEL == 0 { 0 } else { p }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn overwrites_apply_in_discord_order() {
        let roles = HashMap::from([
            ("1".into(), VIEW_CHANNEL | READ_MESSAGE_HISTORY),
            ("7".into(), 0),
        ]);
        let mine = HashSet::from(["7".to_owned()]);
        let base = base("1", "99", "5", &roles, &mine);
        assert_eq!(base, VIEW_CHANNEL | READ_MESSAGE_HISTORY);

        let channel = json!({"permission_overwrites": [
            {"id": "1", "type": 0, "allow": "0", "deny": (VIEW_CHANNEL).to_string()},
            {"id": "7", "type": 0, "allow": (VIEW_CHANNEL).to_string(), "deny": "0"},
        ]});
        let overwrites = Overwrite::parse_all(&channel);
        assert_ne!(
            in_channel(base, &overwrites, "1", "5", &mine) & VIEW_CHANNEL,
            0
        );
        // Without the role, @everyone's deny hides the channel.
        assert_eq!(in_channel(base, &overwrites, "1", "5", &HashSet::new()), 0);
        // A member overwrite wins over roles.
        let member = json!({"permission_overwrites": [
            {"id": "5", "type": 1, "allow": "0", "deny": (READ_MESSAGE_HISTORY).to_string()},
        ]});
        let p = in_channel(base, &Overwrite::parse_all(&member), "1", "5", &mine);
        assert_eq!(p & READ_MESSAGE_HISTORY, 0);
        assert_eq!(base_owner(), ALL);
    }

    fn base_owner() -> u64 {
        base("1", "5", "5", &HashMap::new(), &HashSet::new())
    }
}
