//! Hosted MCP reads: the shared read tools over the Worker's read-only
//! Discord transport, plus the hosted user lookup.

use discord_client::{inbox::read::Raw, rest::Rest};
use discord_mcp_server::{
    contract::{self, ToolFailure},
    params::{FindUserParams, found_user},
    reads,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use worker::Env;

use crate::{discord::DiscordNetwork, protocol::ToolResult as Result};

pub(crate) async fn read(
    env: &Env,
    token: &str,
    name: &str,
    args: &Value,
) -> Result<Option<Value>> {
    if !matches!(
        name,
        contract::GET_ACCOUNT
            | contract::GET_MESSAGE
            | contract::GET_CHANNEL
            | "discord_list_guilds"
            | "discord_list_channels"
            | "discord_list_dms"
            | "discord_read_messages"
            | "discord_search_messages"
            | "discord_list_pins"
            | "discord_recent_mentions"
            | "discord_list_threads"
            | "discord_find_user"
    ) {
        return Ok(None);
    }
    let client = ReadClient {
        network: DiscordNetwork::from_env(env)?,
        token,
    };
    let rest = Rest::new(&client);
    let response = match name {
        contract::GET_ACCOUNT => shared(reads::get_account(&rest).await),
        contract::GET_MESSAGE => shared(reads::get_message(&rest, &parse(args)?).await),
        contract::GET_CHANNEL => shared(reads::get_channel(&rest, &parse(args)?).await),
        "discord_list_guilds" => shared(reads::list_guilds(&rest, &parse(args)?).await),
        "discord_list_channels" => shared(reads::list_channels(&rest, &parse(args)?).await),
        "discord_list_dms" => shared(reads::list_dms(&rest, &parse(args)?).await),
        "discord_read_messages" => shared(reads::read_messages(&rest, &parse(args)?).await),
        "discord_search_messages" => shared(
            reads::search_messages(&rest, &parse(args)?, async |channel| {
                reads::channel_guild(&rest, channel).await
            })
            .await,
        ),
        "discord_list_pins" => shared(reads::list_pins(&rest, &parse(args)?).await),
        "discord_recent_mentions" => shared(reads::recent_mentions(&rest, &parse(args)?).await),
        "discord_list_threads" => shared(reads::list_threads(&rest, &parse(args)?).await),
        "discord_find_user" => client.find_user(&parse(args)?).await,
        _ => unreachable!("handled tool names were checked above"),
    }?;
    Ok(Some(response))
}

struct ReadClient<'a> {
    network: DiscordNetwork,
    token: &'a str,
}

/// The shared read tools reach Discord through this read-only port.
impl discord_client::platform::Http for ReadClient<'_> {
    async fn send(&self, request: discord_client::platform::Request) -> anyhow::Result<Raw> {
        anyhow::ensure!(
            request.method == discord_client::platform::Method::Get,
            "the hosted reader only reads from Discord"
        );
        self.network
            .get(self.token, &request.path, &request.query)
            .await
            .map_err(anyhow::Error::msg)
    }
}

/// A shared read's output, or its structured tool error.
fn shared<T: Serialize>(result: anyhow::Result<T>) -> Result<Value> {
    serialize(result.map_err(|e| ToolFailure::from_error(&e))?)
}

impl ReadClient<'_> {
    async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value> {
        let response = self.network.get(self.token, path, query).await?;
        if response.status == 200 {
            return Ok(response.body);
        }
        Err(ToolFailure::upstream(
            response.status,
            &response.body,
            response.message,
            response.retry_after,
        ))
    }

    async fn find_user(&self, args: &FindUserParams) -> Result<Value> {
        if args.guild_id.is_some() {
            return Err("Use stdio for Discord guild member searches".into());
        }
        let (relationships, channels) = futures::try_join!(
            self.get("/users/@me/relationships", &[]),
            self.get("/users/@me/channels", &[]),
        )?;
        let friends = array(&relationships)?
            .iter()
            .filter(|relation| relation["type"] == 1)
            .filter_map(|relation| found_user(&relation["user"], None));
        let recipients = array(&channels)?
            .iter()
            .flat_map(|channel| channel["recipients"].as_array().into_iter().flatten())
            .filter_map(|user| found_user(user, None));
        serialize(args.results(friends.chain(recipients).collect()))
    }
}

fn parse<T: DeserializeOwned>(args: &Value) -> Result<T> {
    T::deserialize(args).map_err(|error| error.to_string().into())
}

fn array(value: &Value) -> Result<&[Value]> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| "Discord returned an unexpected response".into())
}

fn serialize(value: impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(|error| error.to_string().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hosted_search_returns_marked_hits_and_accepts_missing_count() {
        let page = search_page(&json!({"messages":[
            [
                {"id":"1","channel_id":"6","hit":false},
                {"id":"2","channel_id":"6","hit":true}
            ],
            [{"id":"3","channel_id":"6","hit":false}],
            [{"id":"4","channel_id":"6"}]
        ]}))
        .unwrap();
        let ids: Vec<_> = page
            .messages
            .iter()
            .map(|message| message.id.as_str())
            .collect();
        assert_eq!(ids, ["2", "4"]);
        assert_eq!(page.context["2"][0].id, "1");
        assert_eq!(page.total_results, 0);
    }
}
