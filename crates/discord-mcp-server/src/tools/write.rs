use super::{DiscordServer, ToolResult, done, tool_error};
use crate::params::{EditParams, MessageParams, ReactParams, SendParams};
use discord_client as discord;
use rmcp::{Json, handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router};

/// Discord's message length limit.
const MAX_MESSAGE_CHARS: usize = 2000; // T79, T88
const MAX_FILES: usize = 10; // T80

#[tool_router(router = write_router, vis = "pub(super)")]
impl DiscordServer {
    #[tool]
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

    #[tool]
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

    #[tool]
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

    #[tool]
    async fn discord_add_reaction(
        &self, // T90-T92
        Parameters(p): Parameters<ReactParams>,
    ) -> ToolResult<CallToolResult> {
        let emoji = p
            .emoji
            .strip_prefix("<a:")
            .and_then(|value| value.strip_suffix('>'))
            .unwrap_or(&p.emoji);
        self.discord
            .add_reaction(&p.channel_id, &p.message_id, emoji)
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
