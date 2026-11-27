use super::{DiscordServer, ToolResult, tool_error};
use crate::params::{
    ChannelDetails, ChannelParams, Channels, ChannelsParams, Dms, DmsParams, FindUserParams,
    GetMessage, GuildDetails, GuildPage, Guilds, MentionsParams, Messages, PinPage, PinsParams,
    ReadParams, SearchPage, SearchParams, Threads, ThreadsParams, UnreadChannels, UnreadParams,
    Users, found_user,
};
use discord_client::{self as discord, Query};
use rmcp::{Json, handler::server::wrapper::Parameters, tool, tool_router};

#[tool_router(router = read_router, vis = "pub(super)")]
impl DiscordServer {
    #[tool]
    async fn discord_get_account(&self) -> ToolResult<Json<discord::User>> {
        self.discord
            .whoami()
            .await
            .map(Json)
            .map_err(|e| tool_error(&e))
    }

    #[tool]
    async fn discord_get_channel(
        &self,
        Parameters(p): Parameters<ChannelParams>,
    ) -> ToolResult<Json<ChannelDetails>> {
        let id = crate::contract::discord_id(&p.channel_id, "channel_id")?;
        let channel = self
            .discord
            .rest()
            .channel(id)
            .await
            .map_err(|e| tool_error(&e))?;
        Ok(Json(ChannelDetails::from(channel.raw)))
    }

    #[tool]
    async fn discord_get_message(
        &self,
        Parameters(p): Parameters<GetMessage>,
    ) -> ToolResult<Json<discord::Message>> {
        let query = Query::new().set("around", &p.message_id).set("limit", 1);
        let messages = self
            .discord
            .messages(&p.channel_id, &query)
            .await
            .map_err(|e| tool_error(&e))?;
        messages
            .into_iter()
            .find(|m| p.matches(&m.channel_id, &m.id))
            .map(Json)
            .ok_or_else(|| {
                "Discord could not find that message in the requested channel".to_owned()
            })
    }

    #[tool]
    async fn discord_list_guilds(
        &self,
        Parameters(p): Parameters<GuildPage>,
    ) -> ToolResult<Json<Guilds>> {
        let before = valid_optional_id(p.before.as_deref(), "before")?;
        let after = valid_optional_id(p.after.as_deref(), "after")?;
        let rest = self.discord.rest();
        let guilds = with_rest_options(
            async |page| rest.guild_page(page).await,
            |page| {
                page.limit = Some(p.limit());
                page.before = before;
                page.after = after;
                page.with_counts = p.with_counts;
            },
        )
        .await
        .map_err(|e| tool_error(&e))?;
        Ok(Json(Guilds {
            guilds: guilds
                .into_iter()
                .map(|guild| GuildDetails::from(guild.raw))
                .collect(),
        }))
    }

    #[tool]
    async fn discord_list_channels(
        &self, // T26-T29
        Parameters(p): Parameters<ChannelsParams>,
    ) -> ToolResult<Json<Channels>> {
        let guild = crate::contract::discord_id(&p.guild_id, "guild_id")?;
        let rest = self.discord.rest();
        let channels = rest
            .guild_channels(guild, None)
            .await
            .map_err(|e| tool_error(&e))?
            .into_iter()
            .map(|channel| channel.raw)
            .collect();
        Ok(Json(p.listing(channels)))
    }

    #[tool]
    async fn discord_list_dms(
        &self, // T30-T31
        Parameters(p): Parameters<DmsParams>,
    ) -> ToolResult<Json<Dms>> {
        if p.limit == Some(0) {
            return Ok(Json(Dms { dms: Vec::new() }));
        }
        let channels = self
            .discord
            .rest()
            .private_channels()
            .await
            .map_err(|e| tool_error(&e))?;
        Ok(Json(p.listing(
            channels.into_iter().map(|channel| channel.raw).collect(),
        )))
    }

    #[tool]
    async fn discord_read_messages(
        &self, // T32-T39
        Parameters(p): Parameters<ReadParams>,
    ) -> ToolResult<Json<Messages>> {
        let query = native_query(p.query());
        let mut messages = self
            .discord
            .messages(&p.channel_id, &query)
            .await
            .map_err(|e| tool_error(&e))?;
        if p.newest_first() {
            messages.reverse();
        }
        Ok(Json(self.readable(messages).await))
    }

    #[tool]
    async fn discord_search_messages(
        &self, // T40-T57
        Parameters(p): Parameters<SearchParams>,
    ) -> ToolResult<Json<SearchPage>> {
        let mut pairs = p.query()?;
        if pairs
            .iter()
            .any(|(key, value)| *key == "mentions" && value == "me")
        {
            let user = self.discord.whoami().await.map_err(|e| tool_error(&e))?;
            for (key, value) in &mut pairs {
                if *key == "mentions" && value == "me" {
                    value.clone_from(&user.id);
                }
            }
        }
        let guild_id = match (p.guild_id, p.channel_id.as_deref()) {
            (None, Some(channel)) => self
                .discord
                .guild_of(channel)
                .await
                .map_err(|e| tool_error(&e))?,
            (guild_id, _) => guild_id,
        };
        let channel_filter = guild_id.as_ref().and(p.channel_id.as_deref());
        let query = native_query(pairs).set_opt("channel_id", channel_filter);
        let result = self
            .discord
            .search(guild_id.as_deref(), p.channel_id.as_deref(), &query)
            .await
            .map_err(|e| tool_error(&e))?;
        Ok(Json(SearchPage {
            messages: self.readable(result.messages).await.messages,
            total_results: result.total_results,
            context: std::collections::BTreeMap::new(),
        }))
    }

    #[tool]
    async fn discord_list_pins(
        &self, // T58-T60, M276-M277
        Parameters(p): Parameters<PinsParams>,
    ) -> ToolResult<Json<PinPage>> {
        let channel = crate::contract::discord_id(&p.channel_id, "channel_id")?;
        let rest = self.discord.rest();
        let pins = with_rest_options(
            async |page| rest.pin_page(channel, page).await,
            |page| {
                page.limit = Some(p.limit());
                page.before.clone_from(&p.before);
            },
        )
        .await
        .map_err(|e| tool_error(&e))?;
        let mut page = PinPage::from_items(
            pins.items
                .into_iter()
                .map(|pin| (pin.message.model, pin.pinned_at))
                .collect(),
            pins.has_more,
            p.before.as_deref(),
        )?;
        self.name_mentions(page.messages.iter_mut()).await;
        Ok(Json(page))
    }

    #[tool]
    async fn discord_recent_mentions(
        &self, // T61
        Parameters(p): Parameters<MentionsParams>,
    ) -> ToolResult<Json<Messages>> {
        let query = native_query(p.query());
        let messages = self
            .discord
            .recent_mentions(&query)
            .await
            .map_err(|e| tool_error(&e))?;
        Ok(Json(self.readable(messages).await))
    }

    #[tool]
    async fn discord_list_threads(
        &self, // T62-T65
        Parameters(p): Parameters<ThreadsParams>,
    ) -> ToolResult<Json<Threads>> {
        let query = native_query(p.query()?);
        let mut threads = self
            .discord
            .threads(&p.channel_id, &query)
            .await
            .map_err(|e| tool_error(&e))?;
        let previews = threads.iter_mut().filter_map(|t| t.first_message.as_mut());
        self.discord.resolve_mentions(previews.collect()).await;
        Ok(Json(Threads {
            threads,
            has_more: None,
            total_results: None,
        }))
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

fn native_query(pairs: Vec<(&'static str, String)>) -> Query {
    pairs
        .into_iter()
        .fold(Query::new(), |query, (key, value)| query.set(key, value))
}

fn valid_optional_id(id: Option<&str>, field: &str) -> ToolResult<Option<u64>> {
    id.map(|id| crate::contract::discord_id(id, field))
        .transpose()
}

async fn with_rest_options<T: Default, R>(
    fetch: impl AsyncFnOnce(&T) -> R,
    configure: impl FnOnce(&mut T),
) -> R {
    let mut options = T::default();
    configure(&mut options);
    fetch(&options).await
}
