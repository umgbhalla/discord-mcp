use super::{DiscordServer, ToolResult, done, tool_error};
use crate::params::{EditParams, MessageParams, ReactParams, SendParams};
use discord_client as discord;
use rmcp::{Json, handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router};

/// Discord's message length limit.
const MAX_MESSAGE_CHARS: usize = 2000; // T79, T88
const MAX_FILES: usize = 10; // T80

#[tool_router(router = write_router, vis = "pub(super)")]
impl DiscordServer {
    #[tool(
        description = "Send a message as the user to a channel, thread, or DM, optionally with local files attached. Only send what the user explicitly asked for, and only attach files the user named.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn discord_send_message(
        &self, // T79-T87
        Parameters(p): Parameters<SendParams>,
    ) -> ToolResult<Json<discord::Message>> {
        let files = p.files.unwrap_or_default();
        if files.is_empty() {
            check_content(&p.content)?;
        } else if p.content.chars().count() > MAX_MESSAGE_CHARS {
            return Err(format!(
                "content must be at most {MAX_MESSAGE_CHARS} characters"
            ));
        }
        if files.len() > MAX_FILES {
            return Err(format!("at most {MAX_FILES} files per message"));
        }
        let message = self
            .discord
            .send_message(&p.channel_id, &p.content, p.reply_to.as_deref(), &files)
            .await
            .map_err(|e| tool_error(&e))?;
        Ok(Json(message))
    }

    #[tool(
        description = "Edit one of the user's own messages. Only change what the user asked for.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn discord_edit_message(
        &self, // T88
        Parameters(p): Parameters<EditParams>,
    ) -> ToolResult<Json<discord::Message>> {
        check_content(&p.content)?;
        let message = self
            .discord
            .edit_message(&p.channel_id, &p.message_id, &p.content)
            .await
            .map_err(|e| tool_error(&e))?;
        Ok(Json(message))
    }

    #[tool(
        description = "Delete a message. Works on the user's own messages, and on others' only where the user has Manage Messages. Cannot be undone; only delete what the user explicitly asked to delete.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn discord_delete_message(
        &self, // T89
        Parameters(p): Parameters<MessageParams>,
    ) -> ToolResult<CallToolResult> {
        self.discord
            .delete_message(&p.channel_id, &p.message_id)
            .await
            .map_err(|e| tool_error(&e))?;
        Ok(done("Message deleted."))
    }

    #[tool(
        description = "Add a reaction to a message as the user.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn discord_add_reaction(
        &self, // T90-T92
        Parameters(p): Parameters<ReactParams>,
    ) -> ToolResult<CallToolResult> {
        self.discord
            .add_reaction(&p.channel_id, &p.message_id, &p.emoji)
            .await
            .map_err(|e| tool_error(&e))?;
        Ok(done("Reaction added."))
    }
}

fn check_content(content: &str) -> ToolResult<()> {
    let chars = content.chars().count(); // T79, T88
    if content.trim().is_empty() || chars > MAX_MESSAGE_CHARS {
        return Err(format!("content must be 1-{MAX_MESSAGE_CHARS} characters"));
    }
    Ok(())
}
