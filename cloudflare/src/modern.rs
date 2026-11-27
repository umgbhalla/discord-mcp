//! MCP 2026-07-28 over Streamable HTTP: stateless requests carrying their
//! protocol version and client info in `params._meta`, with the method and
//! tool name mirrored into headers that must match the body. Legacy clients
//! keep using `initialize` through [`crate::protocol::dispatch`].

use std::future::Future;

use serde_json::{Value, json};

use crate::protocol::{INSTRUCTIONS, known_tool, tool_definitions, tool_result};

pub const VERSION: &str = "2026-07-28";
const VERSION_META: &str = "io.modelcontextprotocol/protocolVersion";
/// Every version this server answers, across both eras.
const SUPPORTED: [&str; 3] = ["2025-06-18", "2025-11-25", VERSION];

const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_REQUEST: i64 = -32600;
const HEADER_MISMATCH: i64 = -32020;
const UNSUPPORTED_PROTOCOL_VERSION: i64 = -32022;

/// The mirrored request headers.
pub struct Headers {
    pub version: Option<String>,
    pub method: Option<String>,
    pub name: Option<String>,
}

/// An HTTP status and the body to send; `None` is 202 with no body.
pub struct Reply {
    pub status: u16,
    pub body: Option<Value>,
}

/// Whether a request belongs to the modern, per-request-metadata era.
pub fn is_modern(body: &Value, headers: &Headers) -> bool {
    body["params"]["_meta"].get(VERSION_META).is_some()
        || headers
            .version
            .as_deref()
            .is_some_and(|v| !SUPPORTED[..2].contains(&v))
}

pub async fn dispatch<F, Fut>(body: Value, headers: &Headers, inbox: bool, read: F) -> Reply
where
    F: Fn(String, Value) -> Fut,
    Fut: Future<Output = Result<Value, String>>,
{
    let id = body.get("id").cloned();
    let respond_id = id.clone().unwrap_or(Value::Null);
    let error = |status, code, message: &str, data: Option<Value>| {
        let mut error = json!({"code": code, "message": message});
        if let Some(data) = data {
            error["data"] = data;
        }
        Reply {
            status,
            body: Some(json!({"jsonrpc": "2.0", "id": respond_id, "error": error})),
        }
    };
    let Some(method) = body["method"].as_str().filter(|_| body["jsonrpc"] == "2.0") else {
        return error(400, INVALID_REQUEST, "Invalid Request", None);
    };
    if id.is_none() {
        // This revision defines no client notifications over HTTP; accept and ignore.
        return Reply {
            status: 202,
            body: None,
        };
    }

    let body_version = body["params"]["_meta"][VERSION_META].as_str();
    let Some(header_version) = headers.version.as_deref() else {
        return error(
            400,
            HEADER_MISMATCH,
            "Header mismatch: MCP-Protocol-Version header is missing",
            None,
        );
    };
    if body_version != Some(header_version) {
        return error(
            400,
            HEADER_MISMATCH,
            &format!(
                "Header mismatch: MCP-Protocol-Version header value '{header_version}' does not match body value '{}'",
                body_version.unwrap_or("")
            ),
            None,
        );
    }
    if header_version != VERSION {
        return error(
            400,
            UNSUPPORTED_PROTOCOL_VERSION,
            "Unsupported protocol version",
            Some(json!({"requested": header_version, "supported": SUPPORTED})),
        );
    }
    if headers.method.as_deref() != Some(method) {
        return error(
            400,
            HEADER_MISMATCH,
            &format!(
                "Header mismatch: Mcp-Method header value '{}' does not match body value '{method}'",
                headers.method.as_deref().unwrap_or("")
            ),
            None,
        );
    }

    let result = match method {
        "server/discover" => json!({
            "resultType": "complete",
            "supportedVersions": SUPPORTED,
            "capabilities": {"tools": {}},
            "instructions": INSTRUCTIONS,
            "ttlMs": 0,
            "cacheScope": "private",
            "_meta": {"io.modelcontextprotocol/serverInfo": {"name": "discord-mcp-cloudflare", "version": "0.1.0"}},
        }),
        "tools/list" => json!({
            "resultType": "complete",
            "tools": tool_definitions(inbox),
            "ttlMs": 0,
            "cacheScope": "public",
        }),
        "tools/call" => {
            let name = body["params"]["name"].as_str().unwrap_or_default();
            match headers.name.as_deref().map(decode_header) {
                Some(Some(header)) if header == name => {}
                other => {
                    let shown = other.flatten().unwrap_or_default();
                    return error(
                        400,
                        HEADER_MISMATCH,
                        &format!(
                            "Header mismatch: Mcp-Name header value '{shown}' does not match body value '{name}'"
                        ),
                        None,
                    );
                }
            }
            let arguments = body["params"]
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let outcome = match known_tool(name, inbox) {
                Some(tool) => read(tool.to_owned(), arguments).await,
                None => Err(format!("Unknown read tool: {name}")),
            };
            let mut result = tool_result(outcome);
            result["resultType"] = json!("complete");
            result
        }
        "ping" => json!({"resultType": "complete"}),
        _ => return error(404, METHOD_NOT_FOUND, method, None),
    };
    Reply {
        status: 200,
        body: Some(json!({"jsonrpc": "2.0", "id": id, "result": result})),
    }
}

/// A header value, decoding the `=?base64?...?=` sentinel form. `None` if
/// the encoded form is malformed.
fn decode_header(value: &str) -> Option<String> {
    let Some(encoded) = value
        .strip_prefix("=?base64?")
        .and_then(|rest| rest.strip_suffix("?="))
    else {
        return Some(value.to_owned());
    };
    let mut bits = 0u32;
    let mut count = 0;
    let mut out = Vec::with_capacity(encoded.len() * 3 / 4);
    for byte in encoded.bytes().filter(|b| *b != b'=') {
        let sextet = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(sextet);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push(u8::try_from((bits >> count) & 0xff).ok()?);
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_base64_sentinel() {
        assert_eq!(decode_header("plain").as_deref(), Some("plain"));
        assert_eq!(
            decode_header("=?base64?SGVsbG8sIOS4lueVjA==?=").as_deref(),
            Some("Hello, 世界")
        );
        assert_eq!(decode_header("=?base64?!!?="), None);
    }
}
