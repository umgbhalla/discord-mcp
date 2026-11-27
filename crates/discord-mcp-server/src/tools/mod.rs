//! The MCP tools. Tool errors are returned as `Err(String)`, which rmcp turns
//! into an `isError` result the model can read and act on. Requirement IDs: docs/target/requirements/05-tools-auth.md.

mod auth;
mod inbox;
mod read;
mod write;

use crate::contract;
use discord_client::{self as discord, Discord, LoginSession};
use rmcp::{
    ServerHandler,
    handler::server::router::tool::ToolRouter,
    model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig, Tool},
    tool_handler,
};
use std::sync::Arc;
use tokio::sync::Mutex;

type ToolResult<T> = Result<T, String>;

/// Which opt-in inbox tools the server lists.
#[derive(Clone, Copy, Debug, Default)]
pub struct InboxTools {
    /// `discord_inbox`, `discord_inbox_history` and `discord_inbox_search`.
    pub reads: bool, // T2
    /// `discord_inbox_reply`; only with `reads`.
    pub reply: bool,
}

#[derive(Clone)]
pub struct DiscordServer {
    discord: Arc<Discord>, // T1-T125: native tool surface.
    login: Arc<Mutex<Option<Arc<LoginSession>>>>,
    implementation: Implementation,
    tool_router: ToolRouter<Self>,
    inbox: InboxTools,
}

impl DiscordServer {
    pub fn new(discord: Arc<Discord>, name: &str, version: &str, inbox: InboxTools) -> Self {
        let mut tool_router =
            Self::auth_router() + Self::read_router() + Self::inbox_router() + Self::write_router();
        for tool in contract::TOOLS {
            let route = tool_router
                .map
                .get_mut(tool.name)
                .expect("registered native tool");
            route.attr =
                serde_json::from_value::<Tool>(tool.definition()).expect("valid tool contract");
            let call = route.call.clone();
            route.call = Arc::new(move |mut context| {
                let args = serde_json::Value::Object(context.arguments.take().unwrap_or_default());
                context.arguments = match tool.prepare(args) {
                    Ok(arguments) => Some(arguments),
                    Err(error) => {
                        return Box::pin(std::future::ready(Ok(CallToolResult::error(vec![
                            ContentBlock::text(contract::error_text(&error)),
                        ])
                        .into())));
                    }
                };
                call(context)
            });
            if !tool.native(inbox.reads, inbox.reply) {
                tool_router.disable_route(tool.name);
            }
        }
        Self {
            discord,
            login: Arc::default(),
            // One name on every host; the title says which (HOSTS.md Q4).
            implementation: Implementation::new(name, version)
                .with_title(format!("{name} (local)")),
            tool_router,
            inbox,
        }
    }

    async fn current_login(&self) -> Option<Arc<LoginSession>> {
        self.login.lock().await.clone()
    }

    /// Reuses a running QR login session, or starts a new one.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "QR creation and publication must hold the same lock to prevent duplicate sessions"
    )]
    async fn login_session(&self) -> anyhow::Result<Arc<LoginSession>> {
        let mut slot = self.login.lock().await;
        if let Some(session) = slot.as_ref()
            && !session.status().is_final()
        {
            return Ok(session.clone());
        }
        let session = Arc::new(self.discord.start_login().await?);
        *slot = Some(session.clone());
        Ok(session)
    }
}

#[tool_handler(router = self.tool_router)]
#[expect(
    clippy::unused_async_trait_impl,
    reason = "rmcp's tool_handler generates async handlers"
)]
impl ServerHandler for DiscordServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(self.implementation.clone())
            .with_instructions(contract::instructions(false, self.inbox.reads))
    }
}

/// The error text a tool returns to the model.
fn tool_error(error: &anyhow::Error) -> String {
    if discord::is_auth_error(error) {
        "Not logged in to Discord (or the session expired). Call discord_login to sign in." // T10-T16
            .to_owned()
    } else {
        format!("{error:#}")
    }
}

fn done(message: impl Into<String>) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(message.into())])
}
