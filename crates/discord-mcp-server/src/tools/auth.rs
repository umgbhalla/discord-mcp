use super::{DiscordServer, ToolResult, done, tool_error};
use discord_client::{self as discord, LoginSession, LoginStatus};
use rmcp::{
    handler::server::tool::InputResponses,
    model::{
        CallToolResponse, CallToolResult, ElicitRequest, ElicitRequestParams, ElicitResult,
        ElicitationAction, InputRequest, InputRequests, InputRequiredResult,
    },
    service::{RequestContext, RoleServer},
    tool, tool_router,
};
use std::sync::Arc;

/// Key of the login URL elicitation in multi round-trip requests.
const LOGIN_INPUT: &str = "discord_login";

#[tool_router(router = auth_router, vis = "pub(super)")]
impl DiscordServer {
    #[tool]
    async fn discord_login(
        &self, // T18-T22, A1-A14
        context: RequestContext<RoleServer>,
        InputResponses(responses): InputResponses,
    ) -> ToolResult<CallToolResponse> {
        if self.discord.has_token() {
            // whoami() forgets the token itself if Discord rejects it.
            match self.discord.whoami().await {
                Ok(user) => {
                    return Ok(text(format!(
                        "Logged in as {} (id {}).",
                        user.username, user.id
                    )));
                }
                Err(e) if discord::is_auth_error(&e) => {}
                Err(e) => return Err(tool_error(&e)),
            }
        }

        // MRTR retry (2026-07-28): the user has been shown the URL.
        if let Some(response) = responses.as_ref().and_then(|r| r.get(LOGIN_INPUT)) {
            let accepted = serde_json::from_value::<ElicitResult>(response.clone())
                .is_ok_and(|r| r.action == ElicitationAction::Accept);
            if !accepted {
                return Ok(text("Login cancelled."));
            }
            let session = self.login.lock().await.clone();
            return Ok(session.as_deref().map_or_else(
                || text("Login session expired. Call discord_login to get a new code."),
                Self::login_progress,
            ));
        }

        let session = self.login_session().await.map_err(|e| tool_error(&e))?;
        let message = "Scan the QR code on this page with the Discord mobile app to log in.";
        let url_elicitation = context
            .client_capabilities()
            .and_then(|c| c.elicitation)
            .is_some_and(|e| e.url.is_some());
        let stateless = context
            .protocol_version()
            .is_some_and(|v| !v.has_initialize());

        if url_elicitation && stateless {
            let elicitation = ElicitRequestParams::UrlElicitationParams {
                meta: None,
                message: message.to_owned(),
                url: session.url().to_owned(),
                elicitation_id: LOGIN_INPUT.to_owned(),
            };
            let mut requests = InputRequests::new();
            requests.insert(
                LOGIN_INPUT.to_owned(),
                InputRequest::Elicitation(ElicitRequest::new(elicitation)),
            );
            return Ok(InputRequiredResult::new(Some(requests), None).into());
        }

        if url_elicitation {
            let url = session
                .url()
                .parse::<url::Url>()
                .map_err(|e| e.to_string())?;
            return Ok(
                match context.peer.elicit_url(message, url, LOGIN_INPUT).await {
                    Ok(ElicitationAction::Accept) => Self::login_progress(&session),
                    Ok(_) => text("Login cancelled."),
                    Err(e) => text(format!(
                        "Open {} in a browser and scan the QR code with the Discord mobile app, then call discord_login again. ({e})",
                        session.url()
                    )),
                },
            );
        }

        Ok(match session.status() {
            LoginStatus::Scanned(name) => text(format!(
                "Scanned by {name}; waiting for them to confirm on the phone. Call discord_login again once confirmed."
            )),
            _ => text(format!(
                "Ask the user to open {} in a browser and scan the QR code with the Discord mobile app (Settings -> Scan QR Code). Then call discord_login again to confirm.",
                session.url()
            )),
        })
    }

    #[tool]
    async fn discord_disconnect(&self) -> ToolResult<CallToolResult> {
        self.discord.disconnect(); // T93
        Ok(done(
            "Disconnected from Discord. The next Discord tool call reconnects.",
        ))
    }
}

impl DiscordServer {
    /// Reuses a running QR login session, or starts a new one.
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

    fn login_progress(session: &LoginSession) -> CallToolResponse {
        match session.status() {
            LoginStatus::Done(name) => text(format!("Logged in as {name}.")),
            LoginStatus::Failed(e) => text(format!(
                "Login failed: {e}. Call discord_login to get a new code."
            )),
            LoginStatus::Starting | LoginStatus::Code(_) | LoginStatus::Scanned(_) => {
                text(format!(
                    "Still waiting for the QR scan at {}. Call discord_login again once done.",
                    session.url()
                ))
            }
        }
    }
}

fn text(message: impl Into<String>) -> CallToolResponse {
    done(message).into()
}
