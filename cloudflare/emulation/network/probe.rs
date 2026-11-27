// Compiled into the local emulation artifact only.
use discord_client::gateway_protocol::close_action;
use futures::StreamExt;
use serde_json::{Value, json};
use worker::{
    DurableObject, Env, Request, Response, Result, State, WebsocketEvent, durable_object,
};

use crate::discord::DiscordNetwork;

#[durable_object(fetch)]
pub struct NetworkProbe {
    env: Env,
}

impl DurableObject for NetworkProbe {
    fn new(_: State, env: Env) -> Self {
        Self { env }
    }

    async fn fetch(&self, request: Request) -> Result<Response> {
        let url = request.url()?;
        let resume = url
            .query_pairs()
            .find(|(key, _)| key == "resume")
            .map(|(_, url)| url);
        match gateway(&self.env, resume.as_deref()).await {
            Ok(value) => Response::from_json(&value),
            Err(error) => Response::from_json(&json!({"error": error})),
        }
    }
}

async fn gateway(env: &Env, resume_url: Option<&str>) -> std::result::Result<Value, String> {
    let network = DiscordNetwork::from_env(env)?;
    let ws = network.connect_gateway(resume_url).await?;
    let mut events = ws.events().map_err(|error| error.to_string())?;
    ws.accept().map_err(|error| error.to_string())?;
    let mut resumed = false;
    while let Some(event) = events.next().await {
        match event.map_err(|error| error.to_string())? {
            WebsocketEvent::Close(event) => {
                let code = event.code();
                return Ok(json!({
                    "code": code, "action": format!("{:?}", close_action(code)), "resumed": resumed
                }));
            }
            WebsocketEvent::Message(message) => {
                let packet: Value = serde_json::from_str(&message.text().unwrap_or_default())
                    .map_err(|error| error.to_string())?;
                if packet["op"] == 10 && resume_url.is_some() {
                    ws.send(&json!({
                        "op": 6, "d": {"token": "fixture-token", "session_id": "fixture-session", "seq": 2}
                    })).map_err(|error| error.to_string())?;
                }
                resumed |= packet["t"] == "RESUMED";
            }
        }
    }
    Err("Discord Gateway event stream ended before a close frame".into())
}
