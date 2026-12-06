//! JSON-RPC shared by the HTTP and stdio transports.
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const MCP_PROTOCOL_VERSION: &str = "2026-07-28";
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &[
    MCP_PROTOCOL_VERSION,
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
];
pub(super) const VERSION_META: &str = "io.modelcontextprotocol/protocolVersion";
const CLIENT_CAPABILITIES_META: &str = "io.modelcontextprotocol/clientCapabilities";

#[derive(Debug, Deserialize)]
pub struct RpcRequest {
    pub jsonrpc: String,
    pub id: Option<Value>,
    pub method: String,
    pub params: Option<Value>,
}

#[derive(Debug, Serialize)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    pub(super) fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub(super) fn unsupported(version: &str) -> Self {
        Self {
            code: -32022,
            message: "Unsupported protocol version".to_string(),
            data: Some(json!({"supported": SUPPORTED_PROTOCOL_VERSIONS, "requested": version})),
        }
    }
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for RpcError {}

pub fn rpc_error_response(id: Option<Value>, error: RpcError) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": error})
}

pub fn parse_rpc_request(body: &[u8]) -> Result<RpcRequest, Value> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|_| rpc_error_response(None, RpcError::new(-32700, "Parse error")))?;
    let id = value
        .get("id")
        .filter(|id| id.is_string() || id.is_number())
        .cloned();
    let request: RpcRequest = serde_json::from_value(value.clone())
        .map_err(|_| rpc_error_response(id.clone(), RpcError::new(-32600, "Invalid Request")))?;
    if request.jsonrpc != "2.0"
        || value
            .get("id")
            .is_some_and(|id| !id.is_string() && !id.is_number())
        || request
            .params
            .as_ref()
            .is_some_and(|params| !params.is_object())
    {
        return Err(rpc_error_response(
            id,
            RpcError::new(-32600, "Invalid Request"),
        ));
    }
    Ok(request)
}

/// Batching existed in the 2025-03-26 revision only. Initialization and modern
/// per-request metadata are deliberately excluded from this compatibility path.
pub fn handle_rpc_batch(batch: Vec<Value>) -> Option<Value> {
    if batch.is_empty() {
        return Some(rpc_error_response(
            None,
            RpcError::new(-32600, "Empty batch"),
        ));
    }
    let responses: Vec<Value> = batch
        .into_iter()
        .filter_map(|value| {
            let request = match parse_rpc_request(&serde_json::to_vec(&value).unwrap()) {
                Ok(request) => request,
                Err(error) => return Some(error),
            };
            let id = request.id.clone();
            if request.method == "initialize" || metadata_version(&request).is_some() {
                return Some(rpc_error_response(
                    id,
                    RpcError::new(-32600, "This request cannot be batched"),
                ));
            }
            match handle_request_with_version(request, Some("2025-03-26")) {
                Ok(Some(result)) => Some(json!({"jsonrpc": "2.0", "id": id, "result": result})),
                Ok(None) => None,
                Err(error) => Some(rpc_error_response(id, error)),
            }
        })
        .collect();
    if responses.is_empty() {
        None
    } else {
        Some(Value::Array(responses))
    }
}

pub(super) fn server_identity() -> Value {
    json!({"name": "monobox-mcp", "version": env!("CARGO_PKG_VERSION")})
}

pub(super) fn metadata_version(request: &RpcRequest) -> Option<&Value> {
    request.params.as_ref()?.get("_meta")?.get(VERSION_META)
}

pub fn handle_json_rpc_request(request: RpcRequest) -> Result<Option<Value>, RpcError> {
    handle_request_with_version(request, None)
}

pub(super) fn handle_request_with_version(
    request: RpcRequest,
    http_version: Option<&str>,
) -> Result<Option<Value>, RpcError> {
    // Notifications never receive JSON-RPC responses, including unknown notifications.
    if request.id.is_none() {
        return Ok(None);
    }
    if request.jsonrpc != "2.0" {
        return Err(RpcError::new(-32600, "Invalid Request"));
    }
    let meta_version = metadata_version(&request)
        .map(|value| {
            value
                .as_str()
                .ok_or_else(|| RpcError::new(-32602, "Invalid protocol version metadata"))
        })
        .transpose()?;
    let version = meta_version.or(http_version).unwrap_or("2025-03-26");
    if !SUPPORTED_PROTOCOL_VERSIONS.contains(&version) {
        return Err(RpcError::unsupported(version));
    }
    let modern = version == MCP_PROTOCOL_VERSION;
    if modern {
        let meta = request
            .params
            .as_ref()
            .and_then(|params| params.get("_meta"));
        if meta_version != Some(MCP_PROTOCOL_VERSION)
            || !meta
                .and_then(|meta| meta.get(CLIENT_CAPABILITIES_META))
                .is_some_and(Value::is_object)
        {
            return Err(RpcError::new(
                -32602,
                "Modern requests require protocol version and client capabilities in params._meta",
            ));
        }
    }

    let mut result = match request.method.as_str() {
        "initialize" if !modern => {
            let requested = request
                .params
                .as_ref()
                .and_then(|params| params.get("protocolVersion"))
                .and_then(Value::as_str);
            // Preserve the original fallback for clients that omit protocolVersion.
            let negotiated = match requested {
                Some(version) if SUPPORTED_PROTOCOL_VERSIONS[1..].contains(&version) => version,
                Some(_) => "2025-11-25",
                None => "2024-11-05",
            };
            json!({
                "protocolVersion": negotiated,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": server_identity()
            })
        }
        "ping" if !modern => json!({}),
        "server/discover" if modern => json!({
            "supportedVersions": SUPPORTED_PROTOCOL_VERSIONS,
            "capabilities": {"tools": {}},
            "ttlMs": 0,
            "cacheScope": "private"
        }),
        "tools/list" => {
            if request
                .params
                .as_ref()
                .and_then(|params| params.get("cursor"))
                .is_some_and(|cursor| !cursor.is_null())
            {
                return Err(RpcError::new(
                    -32602,
                    "This server does not issue pagination cursors",
                ));
            }
            json!({"tools": super::tool_definitions()})
        }
        "tools/call" => {
            let params = request
                .params
                .as_ref()
                .ok_or_else(|| RpcError::new(-32602, "Missing tools/call params"))?;
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::new(-32602, "Missing tool name"))?;
            let definitions = super::tool_definitions();
            let definition = definitions
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == name)
                .ok_or_else(|| RpcError::new(-32602, format!("Unknown tool: {name}")))?;
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if !arguments.is_object() {
                return Err(RpcError::new(-32602, "Tool arguments must be an object"));
            }
            let execution = validate_tool_arguments(&arguments, &definition["inputSchema"])
                .and_then(|()| super::call_tool(name, &arguments));
            tool_result(execution, modern)
        }
        _ => {
            return Err(RpcError::new(
                -32601,
                format!("Method not found: {}", request.method),
            ))
        }
    };
    if modern {
        result["resultType"] = json!("complete");
        result["_meta"] = json!({"io.modelcontextprotocol/serverInfo": server_identity()});
        if request.method == "tools/list" {
            result["ttlMs"] = json!(0);
            result["cacheScope"] = json!("private");
        }
    }
    Ok(Some(result))
}

// All current tools have flat primitive schemas; validate before touching local storage.
fn validate_tool_arguments(arguments: &Value, schema: &Value) -> Result<(), String> {
    if let Some(required) = schema["required"].as_array() {
        for key in required.iter().filter_map(Value::as_str) {
            if arguments.get(key).is_none() {
                return Err(format!("Missing required argument: {key}"));
            }
        }
    }
    if let Some(properties) = schema["properties"].as_object() {
        for (key, property) in properties {
            if let Some(value) = arguments.get(key) {
                let valid = match property["type"].as_str() {
                    Some("string") => value.is_string(),
                    Some("integer") => value.is_i64() || value.is_u64(),
                    Some("boolean") => value.is_boolean(),
                    _ => true,
                };
                if !valid {
                    return Err(format!("Invalid type for argument: {key}"));
                }
            }
        }
    }
    Ok(())
}

fn tool_result(execution: Result<Value, String>, modern: bool) -> Value {
    match execution {
        Ok(structured) => {
            let mut result = json!({
                "content": [{"type": "text", "text": serde_json::to_string_pretty(&structured).unwrap()}],
                "isError": false
            });
            // Before 2026-07-28 structuredContent must be an object. Preserve the
            // original JSON text for arrays rather than changing their data shape.
            if modern || structured.is_object() {
                result["structuredContent"] = structured;
            }
            result
        }
        Err(message) => json!({"content": [{"type": "text", "text": message}], "isError": true}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_array_results_preserve_text_without_invalid_structured_content() {
        let result = tool_result(Ok(json!([{"id": 1}])), false);
        assert!(result.get("structuredContent").is_none());
        assert_eq!(
            serde_json::from_str::<Value>(result["content"][0]["text"].as_str().unwrap()).unwrap(),
            json!([{"id": 1}])
        );
        assert_eq!(
            tool_result(Ok(json!([1])), true)["structuredContent"],
            json!([1])
        );
    }

    #[test]
    fn invalid_messages_have_standard_error_codes_and_ids() {
        assert_eq!(
            parse_rpc_request(b"{").unwrap_err()["error"]["code"],
            -32700
        );
        assert_eq!(
            parse_rpc_request(br#"{"jsonrpc":"1.0","id":7,"method":"ping"}"#).unwrap_err()["id"],
            7
        );
        assert_eq!(
            parse_rpc_request(br#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#).unwrap_err()
                ["error"]["code"],
            -32600
        );
    }
}
