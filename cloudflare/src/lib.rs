mod cache;
mod discord;
mod inbox;
mod modern;
mod protocol;
mod unread;

pub use cache::AccountReads;
pub use inbox::AccountInbox;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use worker::*;

async fn read(env: &Env, name: String, args: Value) -> std::result::Result<Value, String> {
    if discord_mcp_server::contract::tool(&name)
        .is_some_and(discord_mcp_server::contract::ToolContract::uses_inbox)
    {
        return inbox_read(env, name, args).await;
    }
    let token = env
        .secret("DISCORD_TOKEN")
        .map_err(|_| "Discord credential unavailable")?
        .to_string();
    let account = format!("{:x}", Sha256::digest(token.as_bytes()));
    let stub = object(env, "ACCOUNT_READS", &account).ok_or("account storage unavailable")?;
    let headers = Headers::new();
    headers
        .set("Authorization", &format!("Bearer {token}"))
        .map_err(|_| "invalid credential")?;
    call_object(&stub, headers, "https://account.internal/read", &name, args).await
}

/// Inbox reads go to the object of this installation's configured account.
/// The object verifies that the credential belongs to that account before
/// opening any stored data.
async fn inbox_read(env: &Env, name: String, args: Value) -> std::result::Result<Value, String> {
    let account = env
        .var("DISCORD_ACCOUNT_ID")
        .map_err(|_| "the inbox needs DISCORD_ACCOUNT_ID")?
        .to_string();
    let installation = env
        .var("INSTALLATION_ID")
        .map_or_else(|_| "default".to_owned(), |v| v.to_string());
    let object_name = format!("inbox:v1:{installation}:{account}");
    let stub = object(env, "ACCOUNT_INBOX", &object_name).ok_or("inbox storage unavailable")?;
    call_object(
        &stub,
        Headers::new(),
        "https://account.internal/inbox",
        &name,
        args,
    )
    .await
}

fn object(env: &Env, binding: &str, name: &str) -> Option<Stub> {
    let namespace = env.durable_object(binding).ok()?;
    namespace.id_from_name(name).ok()?.get_stub().ok()
}

async fn call_object(
    stub: &Stub,
    headers: Headers,
    url: &str,
    name: &str,
    args: Value,
) -> std::result::Result<Value, String> {
    headers
        .set("Content-Type", "application/json")
        .map_err(|_| "invalid request")?;
    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_headers(headers)
        .with_body(Some(json!({"name":name,"args":args}).to_string().into()));
    let request = Request::new_with_init(url, &init).map_err(|_| "invalid request")?;
    let mut response = stub
        .fetch_with_request(request)
        .await
        .map_err(|_| "account service unavailable")?;
    let payload: Value = response
        .json()
        .await
        .map_err(|_| "invalid account response")?;
    if let Some(error) = payload["error"].as_str() {
        return Err(error.to_owned());
    }
    payload
        .get("data")
        .cloned()
        .ok_or_else(|| "missing account response".to_owned())
}

fn inbox_enabled(env: &Env) -> bool {
    env.var("INBOX_ENABLED")
        .is_ok_and(|v| matches!(v.to_string().as_str(), "1" | "true"))
}

#[event(fetch)]
async fn main(mut req: Request, env: Env, _: Context) -> Result<Response> {
    if req.path() != "/mcp" {
        return Response::error("Not found", 404);
    }
    let key = env.secret("MCP_ACCESS_TOKEN")?.to_string();
    let authorization = req.headers().get("Authorization")?.unwrap_or_default();
    let authorized = authorization
        .strip_prefix("Bearer ")
        .is_some_and(|supplied| {
            !key.is_empty()
                && bool::from(
                    Sha256::digest(key.as_bytes()).ct_eq(&Sha256::digest(supplied.as_bytes())),
                )
        });
    if !authorized {
        return Response::error("Unauthorized", 401);
    }
    if req.method() != Method::Post {
        return Response::error("POST required", 405);
    }
    if let Some(origin) = req.headers().get("Origin")? {
        if origin != req.url()?.origin().ascii_serialization() {
            return Response::error("Forbidden origin", 403);
        }
    }
    let headers = modern::Headers {
        version: req.headers().get("MCP-Protocol-Version")?,
        method: req.headers().get("Mcp-Method")?,
        name: req.headers().get("Mcp-Name")?,
    };
    let inbox = inbox_enabled(&env);
    let reply = match req.json::<Value>().await {
        Ok(body) if modern::is_modern(&body, &headers) => {
            modern::dispatch(body, &headers, inbox, |name, args| read(&env, name, args)).await
        }
        Ok(body) => {
            let body = protocol::dispatch(body, inbox, |name, args| read(&env, name, args)).await;
            modern::Reply {
                status: if body.is_some() { 200 } else { 202 },
                body,
            }
        }
        // Unchanged from the legacy server, which answered 200.
        Err(_) => modern::Reply {
            status: 200,
            body: Some(protocol::error_response(Value::Null, -32700, "Parse error")),
        },
    };
    let mut response = match reply.body {
        Some(value) => Response::from_json(&value)?.with_status(reply.status),
        None => Response::empty()?.with_status(202),
    };
    response
        .headers_mut()
        .set("Cache-Control", "private, no-store")?;
    Ok(response)
}
