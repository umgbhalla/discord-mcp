use super::{DiscordServer, ToolResult, tool_error};
use discord_client::{
    self as discord,
    inbox::model::{
        HistoryItem, HistoryQuery, InboxItem, InboxQuery, Page, ReplyOutcome, ReplyRequest,
        SearchHit, SearchQuery,
    },
};
use rmcp::{Json, handler::server::wrapper::Parameters, tool, tool_router};

#[tool_router(router = inbox_router, vis = "pub(super)")]
impl DiscordServer {
    #[tool]
    async fn discord_inbox(
        &self, // T94-T98
        Parameters(q): Parameters<InboxQuery>,
    ) -> ToolResult<Json<Page<InboxItem>>> {
        let mut page = self.discord.inbox(&q).map_err(|e| tool_error(&e))?;
        let previews = page.items.iter_mut().filter_map(|i| i.preview.as_mut());
        self.discord.resolve_mentions(previews.collect()).await;
        Ok(Json(page))
    }

    #[tool]
    async fn discord_inbox_history(
        &self, // T103-T108
        Parameters(q): Parameters<HistoryQuery>,
    ) -> ToolResult<Json<Page<HistoryItem>>> {
        let mut page = self
            .discord
            .inbox_history(&q)
            .await
            .map_err(|e| tool_error(&e))?;
        self.name_mentions(page.items.iter_mut().map(|i| &mut i.message))
            .await;
        Ok(Json(page))
    }

    #[tool]
    async fn discord_inbox_search(
        &self, // T109-T114
        Parameters(q): Parameters<SearchQuery>,
    ) -> ToolResult<Json<Page<SearchHit>>> {
        let mut page = self
            .discord
            .inbox_search(&q)
            .await
            .map_err(|e| tool_error(&e))?;
        let mut messages: Vec<&mut discord::Message> = Vec::new();
        for hit in &mut page.items {
            messages.push(&mut hit.message);
            messages.extend(hit.context.iter_mut());
        }
        self.name_mentions(messages.into_iter()).await;
        Ok(Json(page))
    }

    #[tool]
    async fn discord_inbox_reply(
        &self, // T115-T120
        Parameters(r): Parameters<ReplyRequest>,
    ) -> ToolResult<Json<ReplyOutcome>> {
        let outcome = self
            .discord
            .inbox_reply(&r)
            .await
            .map_err(|e| tool_error(&e))?;
        Ok(Json(outcome))
    }
}
