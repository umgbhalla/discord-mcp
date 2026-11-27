use super::{DiscordServer, ToolResult, tool_error};
use discord_client::inbox::model::{
    HistoryItem, HistoryQuery, InboxItem, InboxQuery, Page, ReplyOutcome, ReplyRequest, SearchHit,
    SearchQuery, Source,
};
use rmcp::{Json, handler::server::wrapper::Parameters, tool, tool_router};

#[tool_router(router = inbox_router, vis = "pub(super)")]
impl DiscordServer {
    #[tool]
    async fn discord_inbox(
        &self, // T94-T98
        Parameters(q): Parameters<InboxQuery>,
    ) -> ToolResult<Json<Page<InboxItem>>> {
        self.discord.inbox(&q).map(Json).map_err(|e| tool_error(&e))
    }

    #[tool]
    async fn discord_inbox_history(
        &self, // T103-T108
        Parameters(q): Parameters<HistoryQuery>,
    ) -> ToolResult<Json<Page<HistoryItem>>> {
        self.discord
            .inbox_history(&q)
            .await
            .map(Json)
            .map_err(|e| tool_error(&e))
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
        if page.source == Source::Cache && !crate::contract::allows_search_fallback(&q) {
            page.items.clear();
        }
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
