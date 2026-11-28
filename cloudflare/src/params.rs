//! Hosted MCP reads: the shared read tools over the Worker's read-only
//! Discord transport, plus the hosted user lookup.

use discord_client::{inbox::read::Raw, rest::Rest};
use discord_mcp_server::{
    contract::{self, ToolFailure},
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
            | contract::GET_GUILD
            | contract::LIST_ROLES
            | contract::GET_MEMBER
            | contract::REACTION_USERS
            | contract::POLL_VOTERS
            | contract::GET_DM
            | contract::LIST_BANS
            | contract::AUDIT_LOG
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
        contract::GET_GUILD => shared(reads::get_guild(&rest, &parse(args)?).await),
        contract::LIST_ROLES => shared(reads::list_roles(&rest, &parse(args)?).await),
        contract::GET_MEMBER => shared(reads::get_member(&rest, &parse(args)?).await),
        contract::REACTION_USERS => shared(reads::list_reaction_users(&rest, &parse(args)?).await),
        contract::POLL_VOTERS => shared(reads::list_poll_voters(&rest, &parse(args)?).await),
        contract::GET_DM => shared(reads::get_dm(&rest, &parse(args)?).await),
        contract::LIST_BANS => shared(reads::list_bans(&rest, &parse(args)?).await),
        contract::AUDIT_LOG => shared(reads::get_audit_log(&rest, &parse(args)?).await),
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
        "discord_find_user" => shared(reads::find_user_without_session(&rest, &parse(args)?).await),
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

fn parse<T: DeserializeOwned>(args: &Value) -> Result<T> {
    T::deserialize(args).map_err(|error| error.to_string().into())
}

fn serialize(value: impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(|error| error.to_string().into())
}
