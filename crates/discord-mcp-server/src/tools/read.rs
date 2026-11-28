use super::{DiscordServer, ToolResult, tool_error};
use crate::params::{
    AuditLog, AuditLogParams, Bans, BansParams, ChannelDetails, ChannelParams, Channels,
    ChannelsParams, DmChannel, DmParams, Dms, DmsParams, FindUserParams, GetMessage, GuildDetails,
    GuildPage, GuildParams, Guilds, Member, MemberParams, MentionsParams, Messages, PinPage,
    PinsParams, PollVotersParams, ReactionUsersParams, ReadParams, Roles, RolesParams, SearchPage,
    SearchParams, Threads, ThreadsParams, UnreadChannels, UnreadParams, UserList, Users,
    found_user,
};
use discord_client as discord;
use rmcp::{Json, handler::server::wrapper::Parameters, tool, tool_router};

#[tool_router(router = read_router, vis = "pub(super)")]
impl DiscordServer {
    #[tool]
    async fn discord_get_account(&self) -> ToolResult<Json<discord::User>> {
        crate::reads::get_account(&self.discord.rest())
            .await
            .map(Json)
            .map_err(|e| tool_error(&e))
    }

    #[tool]
    async fn discord_get_channel(
        &self,
        Parameters(p): Parameters<ChannelParams>,
    ) -> ToolResult<Json<ChannelDetails>> {
        crate::reads::get_channel(&self.discord.rest(), &p)
            .await
            .map(Json)
            .map_err(|e| tool_error(&e))
    }

    #[tool]
    async fn discord_get_guild(
        &self,
        Parameters(p): Parameters<GuildParams>,
    ) -> ToolResult<Json<GuildDetails>> {
        crate::reads::get_guild(&self.discord.rest(), &p)
            .await
            .map(Json)
            .map_err(|e| tool_error(&e))
    }

    #[tool]
    async fn discord_get_dm(
        &self,
        Parameters(p): Parameters<DmParams>,
    ) -> ToolResult<Json<DmChannel>> {
        crate::reads::get_dm(&self.discord.rest(), &p)
            .await
            .map(Json)
            .map_err(|e| tool_error(&e))
    }

    #[tool]
    async fn discord_list_bans(
        &self,
        Parameters(p): Parameters<BansParams>,
    ) -> ToolResult<Json<Bans>> {
        crate::reads::list_bans(&self.discord.rest(), &p)
            .await
            .map(Json)
            .map_err(|e| tool_error(&e))
    }

    #[tool]
    async fn discord_get_audit_log(
        &self,
        Parameters(p): Parameters<AuditLogParams>,
    ) -> ToolResult<Json<AuditLog>> {
        crate::reads::get_audit_log(&self.discord.rest(), &p)
            .await
            .map(Json)
            .map_err(|e| tool_error(&e))
    }

    #[tool]
    async fn discord_list_reaction_users(
        &self,
        Parameters(p): Parameters<ReactionUsersParams>,
    ) -> ToolResult<Json<UserList>> {
        crate::reads::list_reaction_users(&self.discord.rest(), &p)
            .await
            .map(Json)
            .map_err(|e| tool_error(&e))
    }

    #[tool]
    async fn discord_list_poll_voters(
        &self,
        Parameters(p): Parameters<PollVotersParams>,
    ) -> ToolResult<Json<UserList>> {
        crate::reads::list_poll_voters(&self.discord.rest(), &p)
            .await
            .map(Json)
            .map_err(|e| tool_error(&e))
    }

    #[tool]
    async fn discord_list_roles(
        &self,
        Parameters(p): Parameters<RolesParams>,
    ) -> ToolResult<Json<Roles>> {
        crate::reads::list_roles(&self.discord.rest(), &p)
            .await
            .map(Json)
            .map_err(|e| tool_error(&e))
    }

    #[tool]
    async fn discord_get_member(
        &self,
        Parameters(p): Parameters<MemberParams>,
    ) -> ToolResult<Json<Member>> {
        crate::reads::get_member(&self.discord.rest(), &p)
            .await
            .map(Json)
            .map_err(|e| tool_error(&e))
    }

    #[tool]
    async fn discord_get_message(
        &self,
        Parameters(p): Parameters<GetMessage>,
    ) -> ToolResult<Json<discord::Message>> {
        crate::reads::get_message(&self.discord.rest(), &p)
            .await
            .map(Json)
            .map_err(|e| tool_error(&e))
    }

    #[tool]
    async fn discord_list_guilds(
        &self,
        Parameters(p): Parameters<GuildPage>,
    ) -> ToolResult<Json<Guilds>> {
        crate::reads::list_guilds(&self.discord.rest(), &p)
            .await
            .map(Json)
            .map_err(|e| tool_error(&e))
    }

    #[tool]
    async fn discord_list_channels(
        &self, // T26-T29
        Parameters(p): Parameters<ChannelsParams>,
    ) -> ToolResult<Json<Channels>> {
        crate::reads::list_channels(&self.discord.rest(), &p)
            .await
            .map(Json)
            .map_err(|e| tool_error(&e))
    }

    #[tool]
    async fn discord_list_dms(
        &self, // T30-T31
        Parameters(p): Parameters<DmsParams>,
    ) -> ToolResult<Json<Dms>> {
        crate::reads::list_dms(&self.discord.rest(), &p)
            .await
            .map(Json)
            .map_err(|e| tool_error(&e))
    }

    #[tool]
    async fn discord_read_messages(
        &self, // T32-T39
        Parameters(p): Parameters<ReadParams>,
    ) -> ToolResult<Json<Messages>> {
        let page = crate::reads::read_messages(&self.discord.rest(), &p)
            .await
            .map_err(|e| tool_error(&e))?;
        Ok(Json(self.readable(page.messages).await))
    }

    #[tool]
    async fn discord_search_messages(
        &self, // T40-T57
        Parameters(p): Parameters<SearchParams>,
    ) -> ToolResult<Json<SearchPage>> {
        let discord = &self.discord;
        let page = crate::reads::search_messages(&discord.rest(), &p, async |channel| {
            discord.guild_of(channel).await
        })
        .await
        .map_err(|e| tool_error(&e))?;
        Ok(Json(SearchPage {
            messages: self.readable(page.messages).await.messages,
            ..page
        }))
    }

    #[tool]
    async fn discord_list_pins(
        &self, // T58-T60, M276-M277
        Parameters(p): Parameters<PinsParams>,
    ) -> ToolResult<Json<PinPage>> {
        let mut page = crate::reads::list_pins(&self.discord.rest(), &p)
            .await
            .map_err(|e| tool_error(&e))?;
        self.name_mentions(page.messages.iter_mut()).await;
        Ok(Json(page))
    }

    #[tool]
    async fn discord_recent_mentions(
        &self, // T61
        Parameters(p): Parameters<MentionsParams>,
    ) -> ToolResult<Json<Messages>> {
        let page = crate::reads::recent_mentions(&self.discord.rest(), &p)
            .await
            .map_err(|e| tool_error(&e))?;
        Ok(Json(self.readable(page.messages).await))
    }

    #[tool]
    async fn discord_list_threads(
        &self, // T62-T65
        Parameters(p): Parameters<ThreadsParams>,
    ) -> ToolResult<Json<Threads>> {
        let mut page = crate::reads::list_threads(&self.discord.rest(), &p)
            .await
            .map_err(|e| tool_error(&e))?;
        let previews = page
            .threads
            .iter_mut()
            .filter_map(|t| t.thread.first_message.as_mut());
        self.discord.resolve_mentions(previews.collect()).await;
        Ok(Json(page))
    }

    #[tool]
    async fn discord_unread(
        &self, // T66-T71
        Parameters(p): Parameters<UnreadParams>,
    ) -> ToolResult<Json<UnreadChannels>> {
        let mut unread = self
            .discord
            .unread(p.include_muted())
            .await
            .map_err(|e| tool_error(&e))?;
        unread.retain(|row| p.keeps(row.guild_id.as_deref(), row.mentions));
        unread.sort_by_key(|row| UnreadParams::priority(row.mentions));
        unread.truncate(p.limit());
        Ok(Json(UnreadChannels { unread }))
    }

    #[tool]
    async fn discord_find_user(
        &self, // T72-T78
        Parameters(p): Parameters<FindUserParams>,
    ) -> ToolResult<Json<Users>> {
        let users = if let (Some(guild), Some(limit)) = (p.guild_id.as_deref(), p.member_limit) {
            let chunks = self
                .discord
                .request_guild_members(
                    &[guild],
                    discord::MemberFilter::Prefix {
                        query: &p.query,
                        limit,
                    },
                    false,
                )
                .await
                .map_err(|e| tool_error(&e))?;
            chunks
                .iter()
                .flat_map(|chunk| chunk["members"].as_array().into_iter().flatten())
                .filter_map(|member| found_user(&member["user"], member["nick"].as_str()))
                .collect()
        } else {
            self.discord
                .find_users(&p.query, p.guild_id.as_deref())
                .await
                .map_err(|e| tool_error(&e))?
        };
        Ok(Json(p.results(users)))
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
        let texts = messages.flat_map(discord::Message::texts_mut);
        self.discord.resolve_mentions(texts.collect()).await;
    }
}
