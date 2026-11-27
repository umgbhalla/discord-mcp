use super::{DiscordServer, ToolResult, tool_error};
use crate::params::{
    ChannelParams, Channels, ChannelsParams, Dms, DmsParams, FindUserParams, Guilds,
    MentionsParams, Messages, ReadParams, SearchParams, Threads, ThreadsParams, UnreadChannels,
    UnreadParams, Users,
};
use discord_client::{self as discord, Query, parse_snowflake};
use rmcp::{Json, handler::server::wrapper::Parameters, tool, tool_router};

#[tool_router(router = read_router, vis = "pub(super)")]
impl DiscordServer {
    #[tool(
        description = "List the Discord servers (guilds) the user is a member of.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn discord_list_guilds(&self) -> ToolResult<Json<Guilds>> {
        let guilds = self.discord.guilds().await.map_err(|e| tool_error(&e))?; // T23-T25
        Ok(Json(Guilds { guilds }))
    }

    #[tool(
        description = "List channels of a server in display order, including categories (parent_id links a channel to its category). Big servers have hundreds of channels: pass query to filter by name.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn discord_list_channels(
        &self, // T26-T29
        Parameters(p): Parameters<ChannelsParams>,
    ) -> ToolResult<Json<Channels>> {
        let channels = self
            .discord
            .channels(&p.guild_id, p.query.as_deref())
            .await
            .map_err(|e| tool_error(&e))?;
        Ok(Json(Channels { channels }))
    }

    #[tool(
        description = "List the user's direct message and group DM conversations, most recently active first.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn discord_list_dms(
        &self, // T30-T31
        Parameters(p): Parameters<DmsParams>,
    ) -> ToolResult<Json<Dms>> {
        let dms = self
            .discord
            .dms(p.limit.unwrap_or(50))
            .await
            .map_err(|e| tool_error(&e))?;
        Ok(Json(Dms { dms }))
    }

    #[tool(
        description = "Read messages from a channel, thread, or DM, oldest first. Without before/after/around returns the latest messages. Page back with before=<oldest id>.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn discord_read_messages(
        &self, // T32-T39
        Parameters(p): Parameters<ReadParams>,
    ) -> ToolResult<Json<Messages>> {
        let query = Query::new()
            .set("limit", p.limit.unwrap_or(50).clamp(1, 100))
            .set_opt("before", p.before)
            .set_opt("after", p.after)
            .set_opt("around", p.around);
        let messages = self
            .discord
            .messages(&p.channel_id, &query)
            .await
            .map_err(|e| tool_error(&e))?;
        Ok(Json(self.readable(messages).await))
    }

    #[tool(
        description = "Search messages in a server or a DM using Discord's search. Returns up to 25 hits, newest first, plus total_results. Use discord_read_messages with around=<id> for context.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn discord_search_messages(
        &self, // T40-T57
        Parameters(p): Parameters<SearchParams>,
    ) -> ToolResult<Json<discord::SearchResult>> {
        let mentions = match p.mentions.as_deref() {
            Some("me") => Some(self.discord.whoami().await.map_err(|e| tool_error(&e))?.id),
            other => other.map(str::to_owned),
        };
        // Only DMs have their own search; a server channel is a filter on its
        // server's search.
        let guild_id = match (p.guild_id, p.channel_id.as_deref()) {
            (None, Some(channel)) => self
                .discord
                .guild_of(channel)
                .await
                .map_err(|e| tool_error(&e))?,
            (guild_id, _) => guild_id,
        };
        let channel_filter = guild_id.as_ref().and(p.channel_id.clone());
        let query = Query::new()
            .set("limit", 25)
            // Discord leaves NSFW channels out unless asked, even when
            // searching one; it ignores this for accounts that can't see them.
            .set("include_nsfw", true)
            .set_opt("channel_id", channel_filter)
            .set_opt("content", p.content)
            .set_opt("author_id", p.author_id)
            .set_opt("has", p.has)
            .set_opt("mentions", mentions)
            .set_opt(
                "max_id",
                p.before.as_deref().map(parse_snowflake).transpose()?,
            )
            .set_opt(
                "min_id",
                p.after.as_deref().map(parse_snowflake).transpose()?,
            )
            .set_opt("pinned", p.pinned)
            .set_opt("offset", p.offset);
        let mut result = self
            .discord
            .search(guild_id.as_deref(), p.channel_id.as_deref(), &query)
            .await
            .map_err(|e| tool_error(&e))?;
        result.messages = self.readable(result.messages).await.messages;
        Ok(Json(result))
    }

    #[tool(
        description = "List pinned messages of a channel, thread, or DM.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn discord_list_pins(
        &self, // T58-T60, M276-M277
        Parameters(p): Parameters<ChannelParams>,
    ) -> ToolResult<Json<Messages>> {
        let messages = self
            .discord
            .pins(&p.channel_id)
            .await
            .map_err(|e| tool_error(&e))?;
        Ok(Json(self.readable(messages).await))
    }

    #[tool(
        description = "Messages from the last 7 days that mentioned the user (directly, by role, or @everyone), newest first. Good for \"what did I miss\".",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn discord_recent_mentions(
        &self, // T61
        Parameters(p): Parameters<MentionsParams>,
    ) -> ToolResult<Json<Messages>> {
        let query = Query::new()
            .set("limit", p.limit.unwrap_or(25).clamp(1, 100))
            .set("roles", true)
            .set("everyone", true)
            .set_opt("guild_id", p.guild_id)
            .set_opt("before", p.before);
        let messages = self
            .discord
            .recent_mentions(&query)
            .await
            .map_err(|e| tool_error(&e))?;
        Ok(Json(self.readable(messages).await))
    }

    #[tool(
        description = "List threads in a channel, or posts in a forum channel, most recently active first, with the start of each forum post. Read a thread with discord_read_messages using its id.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn discord_list_threads(
        &self, // T62-T65
        Parameters(p): Parameters<ThreadsParams>,
    ) -> ToolResult<Json<Threads>> {
        let query = Query::new()
            .set("sort_by", "last_message_time")
            .set("sort_order", "desc")
            .set("limit", 25)
            .set_opt("name", p.query)
            .set_opt("archived", p.archived)
            .set_opt("offset", p.offset);
        let mut threads = self
            .discord
            .threads(&p.channel_id, &query)
            .await
            .map_err(|e| tool_error(&e))?;
        let previews = threads.iter_mut().filter_map(|t| t.first_message.as_mut());
        self.discord.resolve_mentions(previews.collect()).await;
        Ok(Json(Threads { threads }))
    }

    #[tool(
        description = "Channels and DMs with unread messages, by Discord's read state (what the official apps show as unread), ones that mention the user first. Read one with discord_read_messages after=<last_read_message_id>. Reading through these tools does not mark anything as read.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn discord_unread(
        &self, // T66-T71
        Parameters(p): Parameters<UnreadParams>,
    ) -> ToolResult<Json<UnreadChannels>> {
        let mut unread = self
            .discord
            .unread(p.include_muted.unwrap_or(false))
            .await
            .map_err(|e| tool_error(&e))?;
        unread.truncate(p.limit.unwrap_or(30));
        Ok(Json(UnreadChannels { unread }))
    }

    #[tool(
        description = "Find users by the start of their username, display name or server nickname, to get IDs for search filters. Searches friends and DM partners, and a server's members when guild_id is given.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn discord_find_user(
        &self, // T72-T78
        Parameters(p): Parameters<FindUserParams>,
    ) -> ToolResult<Json<Users>> {
        let mut users = self
            .discord
            .find_users(&p.query, p.guild_id.as_deref())
            .await
            .map_err(|e| tool_error(&e))?;
        users.truncate(25);
        Ok(Json(Users { users }))
    }
}

impl DiscordServer {
    /// Wraps messages for output, with role and channel mentions named.
    async fn readable(&self, mut messages: Vec<discord::Message>) -> Messages {
        self.name_mentions(messages.iter_mut()).await;
        Messages { messages }
    }

    /// Names role and channel mentions in message text and reply previews.
    pub(super) async fn name_mentions<'message>(
        &self,
        messages: impl Iterator<Item = &'message mut discord::Message>,
    ) {
        let texts =
            messages.flat_map(|m| std::iter::once(&mut m.content).chain(m.reply_preview.as_mut()));
        self.discord.resolve_mentions(texts.collect()).await;
    }
}
