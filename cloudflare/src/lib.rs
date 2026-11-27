pub mod activity;
mod cache;
mod discord;
mod inbox;
mod modern;
mod params;
mod platform;
mod protocol;
mod unread;
pub mod webhook;

pub use cache::AccountReads;
pub use inbox::AccountInbox;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use worker::*;

async fn read(env: &Env, name: String, mut args: Value) -> protocol::ToolResult<Value> {
    use discord_mcp_server::{contract, params::UnreadParams};

    if contract::tool(&name).is_some_and(contract::ToolContract::uses_inbox) {
        let withhold_fallback = if name == contract::SEARCH {
            let query = serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            !contract::allows_search_fallback(&query)
        } else {
            false
        };
        let mut page = inbox_read(env, name, args).await?;
        if withhold_fallback
            && page["source"] == "cache"
            && let Some(items) = page["items"].as_array_mut()
        {
            items.clear();
        }
        return Ok(page);
    }
    let token = env
        .secret("DISCORD_TOKEN")
        .map_err(|_| "Discord credential unavailable")?
        .to_string();
    if name == contract::UNREAD {
        let filter: UnreadParams =
            serde_json::from_value(args.clone()).map_err(|error| error.to_string())?;
        // Filter and order the full projection before applying the caller's limit.
        args["limit"] = json!(u64::MAX);
        let mut data = if inbox_enabled(env) || env.var("DISCORD_ACCOUNT_ID").is_ok() {
            inbox_read(env, name, args).await?
        } else {
            discord::read(&name, &args, &token).await?
        };
        let rows = data["unread"]
            .as_array_mut()
            .ok_or("invalid unread response")?;
        rows.retain(|row| filter.keeps(row["guild_id"].as_str(), row["mentions"].as_u64()));
        rows.sort_by_key(|row| UnreadParams::priority(row["mentions"].as_u64()));
        rows.truncate(filter.limit());
        return Ok(data);
    }

    params::read(env, &token, &name, &args)
        .await?
        .ok_or_else(|| format!("Unknown read tool: {name}").into())
}

/// Inbox reads go to the object of this installation's configured account.
/// The object verifies that the credential belongs to that account before
/// opening any stored data.
async fn inbox_read(env: &Env, name: String, args: Value) -> std::result::Result<Value, String> {
    let account = env
        .var("DISCORD_ACCOUNT_ID")
        .map_err(|_| "the inbox needs DISCORD_ACCOUNT_ID")?
        .to_string();
    let account = discord_mcp_server::contract::discord_id(&account, "DISCORD_ACCOUNT_ID")?;
    let installation = env
        .var("INSTALLATION_ID")
        .map_or_else(|_| "default".to_owned(), |v| v.to_string());
    let object_name = format!("inbox:v1:{installation}:{account}");
    let stub = object(env, "ACCOUNT_INBOX", &object_name).ok_or("inbox storage unavailable")?;
    call_inbox(&stub, &name, args).await
}

fn object(env: &Env, binding: &str, name: &str) -> Option<Stub> {
    let namespace = env.durable_object(binding).ok()?;
    namespace.id_from_name(name).ok()?.get_stub().ok()
}

async fn call_inbox(stub: &Stub, name: &str, args: Value) -> std::result::Result<Value, String> {
    let headers = Headers::new();
    headers
        .set("Content-Type", "application/json")
        .map_err(|_| "invalid request")?;
    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_headers(headers)
        .with_body(Some(json!({"name":name,"args":args}).to_string().into()));
    let request = Request::new_with_init("https://account.internal/inbox", &init)
        .map_err(|_| "invalid request")?;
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
    if let Some(origin) = req.headers().get("Origin")?
        && origin != req.url()?.origin().ascii_serialization()
    {
        return Response::error("Forbidden origin", 403);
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
        Err(_) => modern::Reply {
            status: if modern::is_modern(&Value::Null, &headers) {
                400
            } else {
                200
            },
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
