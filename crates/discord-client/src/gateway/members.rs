//! Request Guild Members (op 8) and its nonce-correlated chunk responses.
//! <https://docs.discord.food/gateway/gateway-events#request-guild-members>

use std::collections::BTreeMap;

use anyhow::{Result, bail};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub enum MemberFilter<'a> {
    Prefix {
        query: &'a str,
        limit: u8,
    },
    UserIds(&'a [&'a str]),
    /// Requires permission to list the entire membership on Discord.
    All,
}

fn valid_id(id: &str) -> bool {
    id.bytes().all(|c| c.is_ascii_digit()) && id.parse::<u64>().is_ok_and(|n| n != 0)
}

pub(super) fn request(
    guilds: &[&str],
    filter: MemberFilter<'_>,
    presences: bool,
    nonce: &str,
) -> Result<Value> {
    if guilds.is_empty() || !guilds.iter().all(|id| valid_id(id)) {
        bail!("supply one or more guild IDs");
    }
    let mut data = json!({"guild_id":guilds, "presences":presences, "nonce":nonce});
    match filter {
        MemberFilter::Prefix { query, limit } => {
            if query.trim().is_empty() || !(1..=100).contains(&limit) {
                bail!("member search needs a non-empty prefix and a limit of 1 to 100");
            }
            data["query"] = json!(query);
            data["limit"] = json!(limit);
        }
        MemberFilter::UserIds(ids) => {
            if !(1..=100).contains(&ids.len()) || !ids.iter().all(|id| valid_id(id)) {
                bail!("supply between 1 and 100 member IDs");
            }
            data["user_ids"] = json!(ids);
        }
        MemberFilter::All => {
            data["query"] = json!("");
            data["limit"] = json!(0);
        }
    }
    let command = json!({"op":8,"d":data});
    if command.to_string().len() > 4096 {
        bail!("member request exceeds the Gateway payload limit");
    }
    Ok(command)
}

#[derive(Default)]
struct GuildChunks {
    count: Option<u64>,
    by_index: BTreeMap<u64, Value>,
}

pub(super) struct MemberChunks(BTreeMap<String, GuildChunks>);

impl MemberChunks {
    pub fn new(guilds: &[&str]) -> Self {
        Self(
            guilds
                .iter()
                .map(|&id| (id.to_owned(), GuildChunks::default()))
                .collect(),
        )
    }

    pub fn accept(&mut self, chunk: &Value) -> Result<bool> {
        let Some(guild) = chunk["guild_id"].as_str().and_then(|id| self.0.get_mut(id)) else {
            return Ok(false);
        };
        let (Some(index), Some(count)) =
            (chunk["chunk_index"].as_u64(), chunk["chunk_count"].as_u64())
        else {
            bail!("Discord returned a member chunk without its position");
        };
        if index >= count
            || guild.count.is_some_and(|expected| expected != count)
            || !chunk["members"].is_array()
        {
            bail!("Discord returned an inconsistent member chunk");
        }
        guild.count = Some(count);
        guild.by_index.entry(index).or_insert_with(|| chunk.clone());
        Ok(self
            .0
            .values()
            .all(|g| g.count == Some(g.by_index.len() as u64)))
    }

    pub fn finish(self) -> Vec<Value> {
        self.0
            .into_values()
            .flat_map(|g| g.by_index.into_values())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_presence_request_assembles_each_guild_once() {
        let data = request(&["1", "2"], MemberFilter::UserIds(&["5"]), true, "n").unwrap();
        assert_eq!(
            data["d"],
            json!({"guild_id":["1","2"],"nonce":"n","presences":true,"user_ids":["5"]})
        );
        let mut chunks = MemberChunks::new(&["1", "2"]);
        let chunk = |id, index, count| json!({"guild_id":id,"chunk_index":index,"chunk_count":count,"members":[],"not_found":["5"]});
        assert!(!chunks.accept(&chunk("2", 0, 1)).unwrap());
        assert!(!chunks.accept(&chunk("1", 1, 2)).unwrap());
        assert!(!chunks.accept(&chunk("1", 1, 2)).unwrap());
        assert!(chunks.accept(&chunk("1", 0, 2)).unwrap());
        assert_eq!(chunks.finish().len(), 3);
    }
}
