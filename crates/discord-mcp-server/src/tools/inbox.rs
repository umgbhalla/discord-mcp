use super::{DiscordServer, ToolResult, tool_error};
use crate::contract;
use discord_client::{
    self as discord,
    inbox::model::{
        HistoryItem, HistoryQuery, InboxItem, InboxQuery, Page, ReplyOutcome, ReplyRequest,
        SearchHit, SearchQuery,
    },
};
use rmcp::{Json, handler::server::wrapper::Parameters, model::JsonObject, tool, tool_router};
use std::sync::Arc;

#[tool_router(router = inbox_router, vis = "pub(super)")]
impl DiscordServer {
    #[tool(
        description = contract::INBOX_DESCRIPTION,
        input_schema = contract_schema(contract::INBOX, Schema::Input),
        output_schema = contract_schema(contract::INBOX, Schema::Output),
        annotations(
            title = "Discord inbox",
            read_only_hint = true,
            open_world_hint = true
        )
    )]
    async fn discord_inbox(
        &self, // T94-T98
        Parameters(q): Parameters<InboxQuery>,
    ) -> ToolResult<Json<Page<InboxItem>>> {
        let mut page = self.discord.inbox(&q).map_err(|e| tool_error(&e))?;
        let previews = page.items.iter_mut().filter_map(|i| i.preview.as_mut());
        self.discord.resolve_mentions(previews.collect()).await;
        Ok(Json(page))
    }

    #[tool(
        description = contract::HISTORY_DESCRIPTION,
        input_schema = contract_schema(contract::HISTORY, Schema::Input),
        output_schema = contract_schema(contract::HISTORY, Schema::Output),
        annotations(
            title = "Discord conversation history",
            read_only_hint = true,
            open_world_hint = true
        )
    )]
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

    #[tool(
        description = contract::SEARCH_DESCRIPTION,
        input_schema = contract_schema(contract::SEARCH, Schema::Input),
        output_schema = contract_schema(contract::SEARCH, Schema::Output),
        annotations(
            title = "Search Discord conversations",
            read_only_hint = true,
            open_world_hint = true
        )
    )]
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

    #[tool(
        description = contract::REPLY_DESCRIPTION,
        input_schema = contract_schema(contract::REPLY, Schema::Input),
        output_schema = contract_schema(contract::REPLY, Schema::Output),
        annotations(
            title = "Reply to a Discord message",
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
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

#[derive(Clone, Copy)]
enum Schema {
    Input,
    Output,
}

/// A schema exactly as the shared contract publishes it, so stdio and the
/// Worker list identical inbox tool definitions.
fn contract_schema(name: &str, which: Schema) -> Arc<JsonObject> {
    let tool = contract::TOOLS.iter().find(|t| t.name == name); // T8
    let schema = tool.map(|t| match which {
        Schema::Input => (t.input_schema)(),
        Schema::Output => (t.output_schema)(),
    });
    match schema {
        Some(serde_json::Value::Object(object)) => Arc::new(object),
        _ => Arc::default(),
    }
}
