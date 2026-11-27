//! Stateless JSON-RPC dispatcher for the read-only Cloudflare MCP variant.

use std::future::Future;

use discord_mcp_server::contract::{self, ToolFailure};
use serde_json::{Value, json};

pub(super) type ToolResult<T> = Result<T, ToolFailure>;

/// Dispatch one JSON-RPC message. Notifications have no response and return `None`.
/// The callback owns the tool invocation so this module has no client state.
/// With `inbox`, the shared read-only inbox tools are listed and callable
/// too; the native-only reply never is.
pub async fn dispatch<F, Fut>(message: Value, inbox: bool, read: F) -> Option<Value>
where
    F: Fn(String, Value) -> Fut,
    Fut: Future<Output = ToolResult<Value>>,
{
    let object = match message.as_object() {
        Some(object) => object,
        None => return Some(error_response(Value::Null, -32600, "Invalid Request")),
    };
    let id = object.get("id");
    let response_id = id.filter(|id| valid_id(id)).cloned().unwrap_or(Value::Null);

    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        || id.is_some_and(|id| !valid_id(id))
    {
        return Some(error_response(response_id, -32600, "Invalid Request"));
    }

    let method = match object.get("method").and_then(Value::as_str) {
        Some(method) => method,
        None => {
            return Some(error_response(response_id, -32600, "Invalid Request"));
        }
    };
    id?;
    let params = object.get("params").cloned().unwrap_or_else(|| json!({}));

    match method {
        "notifications/initialized" | "notifications/cancelled" => None,
        "initialize" => Some(json!({
            "jsonrpc":"2.0",
            "id":response_id,
            "result":{
                "protocolVersion": legacy_version(&params),
                "capabilities":{"tools":{"listChanged":false}},
                "serverInfo":{"name":"discord-mcp","title":"discord-mcp (hosted)","version":"0.1.0"},
                "instructions":contract::instructions(true, inbox)
            }
        })),
        "ping" => Some(json!({"jsonrpc":"2.0", "id":response_id, "result":{}})),
        "tools/list" => Some(json!({
            "jsonrpc":"2.0",
            "id":response_id,
            "result":{"tools":tool_definitions(inbox)}
        })),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str);
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match prepare_call(name.unwrap_or_default(), arguments, inbox) {
                Err(message) => Some(error_response(response_id, INVALID_PARAMS, &message)),
                Ok((name, args)) => Some(tool_call_response(response_id, read(name, args).await)),
            }
        }
        _ => Some(error_response(response_id, -32601, "Method not found")),
    }
}

/// The requested version when this server supports it, else the latest
/// legacy version (MCP version negotiation).
fn legacy_version(params: &Value) -> &'static str {
    contract::SUPPORTED_VERSIONS
        .into_iter()
        .find(|version| params["protocolVersion"] == *version)
        .unwrap_or(contract::LATEST_LEGACY_VERSION)
}

pub(super) fn valid_id(id: &Value) -> bool {
    id.is_string() || id.is_i64() || id.is_u64()
}

/// Every tool this deployment lists, for either protocol era.
pub fn tool_definitions(inbox: bool) -> Vec<Value> {
    contract::hosted_tools(inbox)
        .map(contract::ToolContract::definition)
        .collect()
}

/// JSON-RPC "Invalid params": MCP reports an unknown tool or arguments that
/// fail the tool's schema as a protocol error, not as a tool result.
pub const INVALID_PARAMS: i64 = -32602;

/// Resolves a hosted tool and validates its arguments against the contract.
pub fn prepare_call(name: &str, args: Value, inbox: bool) -> Result<(String, Value), String> {
    let tool = contract::tool(name)
        .filter(|tool| tool.hosted(inbox))
        .ok_or_else(|| format!("Unknown tool: {name}"))?;
    let args = tool.prepare(args)?;
    Ok((tool.name.to_owned(), Value::Object(args)))
}

fn tool_call_response(id: Value, result: ToolResult<Value>) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "result":tool_result(result)})
}

/// A `tools/call` result: structured content plus its text rendering.
pub fn tool_result(result: ToolResult<Value>) -> Value {
    match result {
        Ok(value) => json!({
            "content":[{"type":"text","text":value.to_string()}],
            "structuredContent":value,
            "isError":false
        }),
        Err(error) => json!({
            "content":[{"type":"text","text":json!(error).to_string()}],
            "isError":true
        }),
    }
}

pub fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "error":{"code":code,"message":message}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_errors_do_not_use_success_schema() {
        let result = tool_result(Err("rate limited".into()));
        assert_eq!(result["isError"], true);
        assert!(result.get("structuredContent").is_none());
        assert_eq!(result["content"][0]["type"], "text");
    }

    #[test]
    fn tool_errors_keep_upstream_status_and_available_delay() {
        for (status, body, delay, expected) in [
            (429, json!({"retry_after":0.125}), None, Some(0.125)),
            (429, Value::Null, Some(1.5), Some(1.5)),
            (429, Value::Null, None, None),
            (
                202,
                json!({"code":110_000,"retry_after":0}),
                None,
                Some(0.0),
            ),
        ] {
            let result = tool_result(Err(ToolFailure::upstream(status, &body, None, delay)));
            let error: Value =
                serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(error["status"], status);
            assert_eq!(error["code"], body["code"]);
            assert_eq!(error["retry_after"].as_f64(), expected);
            assert_eq!(error.get("retry_after").is_some(), expected.is_some());
        }
    }
}
