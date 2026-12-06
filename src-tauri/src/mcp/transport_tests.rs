use super::*;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

fn exchange(method: &str, headers: &str, body: &str) -> (u16, String) {
    exchange_raw(&format!("{method} /mcp/test-token HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\n{headers}Content-Length: {}\r\n\r\n{body}", body.len()))
}

fn exchange_raw(request: &str) -> (u16, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        handle_http_connection(stream, "test-token").unwrap();
    });
    let mut client = TcpStream::connect(address).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    client.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    client.read_to_string(&mut response).unwrap();
    server.join().unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    (
        head.split_whitespace().nth(1).unwrap().parse().unwrap(),
        body.to_string(),
    )
}

fn modern_request(method: &str) -> Value {
    json!({"jsonrpc":"2.0", "id":1, "method":method, "params":{"_meta":{
        "io.modelcontextprotocol/protocolVersion":"2026-07-28",
        "io.modelcontextprotocol/clientCapabilities":{}
    }}})
}

#[test]
fn http_initialize_negotiates_existing_client_versions() {
    for version in ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"] {
        let body = json!({"jsonrpc":"2.0", "id":1, "method":"initialize", "params":{
            "protocolVersion":version,"capabilities":{},"clientInfo":{"name":"test","version":"1"}
        }})
        .to_string();
        let (status, body) = exchange("POST", "", &body);
        assert_eq!(status, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["result"]["protocolVersion"],
            version
        );
    }
}

#[test]
fn http_modern_discovery_and_tools_do_not_need_initialize() {
    for method in ["server/discover", "tools/list"] {
        let headers = format!("MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: {method}\r\n");
        let (status, body) = exchange("POST", &headers, &modern_request(method).to_string());
        assert_eq!(status, 200);
        let result = &serde_json::from_str::<Value>(&body).unwrap()["result"];
        assert_eq!(result["resultType"], "complete");
        assert!(result["ttlMs"].is_number());
        assert_eq!(result["cacheScope"], "private");
        if method == "server/discover" {
            assert!(result["supportedVersions"]
                .as_array()
                .unwrap()
                .contains(&json!("2026-07-28")));
        } else {
            assert_eq!(result["tools"].as_array().unwrap().len(), 16);
        }
    }
}

#[test]
fn http_rejects_mismatched_modern_headers() {
    let (status, body) = exchange(
        "POST",
        "MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/call\r\n",
        &modern_request("tools/list").to_string(),
    );
    assert_eq!(status, 400);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["error"]["code"],
        -32020
    );
}

#[test]
fn http_rejects_untrusted_origin() {
    let (status, _) = exchange(
        "POST",
        "Origin: https://attacker.example\r\n",
        &json!({"jsonrpc":"2.0","id":1,"method":"ping"}).to_string(),
    );
    assert_eq!(status, 403);
}

#[test]
fn http_unknown_notification_has_no_json_rpc_response() {
    let (status, body) = exchange(
        "POST",
        "",
        r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":123}}"#,
    );
    assert_eq!(status, 202);
    assert!(body.is_empty());
}

#[test]
fn http_modern_unknown_version_returns_supported_versions() {
    let mut request = modern_request("tools/list");
    request["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"] = json!("2099-01-01");
    let (status, body) = exchange(
        "POST",
        "MCP-Protocol-Version: 2099-01-01\r\nMcp-Method: tools/list\r\n",
        &request.to_string(),
    );
    assert_eq!(status, 400);
    let error = &serde_json::from_str::<Value>(&body).unwrap()["error"];
    assert_eq!(error["code"], -32022);
    assert!(error["data"]["supported"]
        .as_array()
        .unwrap()
        .contains(&json!("2026-07-28")));
}

#[test]
fn http_legacy_tool_listing_and_get_405_still_work() {
    let (status, body) = exchange(
        "POST",
        "MCP-Protocol-Version: 2025-11-25\r\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    );
    assert_eq!(status, 200);
    let result = &serde_json::from_str::<Value>(&body).unwrap()["result"];
    assert!(result.get("resultType").is_none());
    assert_eq!(result["tools"].as_array().unwrap().len(), 16);
    assert!(result["tools"]
        .as_array()
        .unwrap()
        .iter()
        .all(|tool| tool["annotations"]["readOnlyHint"] == true));
    assert_eq!(exchange("GET", "", "").0, 405);
    assert_eq!(exchange("DELETE", "", "").0, 405);
}

#[test]
fn http_tool_errors_are_visible_to_the_agent() {
    for modern in [false, true] {
        let mut request = if modern {
            modern_request("tools/call")
        } else {
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{}})
        };
        request["params"]["name"] = json!("get_workspace");
        request["params"]["arguments"] = json!({"workspace_slug_name":42});
        let headers = if modern {
            "MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/call\r\nMcp-Name: get_workspace\r\n"
        } else {
            ""
        };
        let (status, body) = exchange("POST", headers, &request.to_string());
        assert_eq!(status, 200);
        let result = &serde_json::from_str::<Value>(&body).unwrap()["result"];
        assert_eq!(result["isError"], true);
        assert!(result["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("workspace_slug_name"));
    }
}

#[test]
fn http_modern_tool_name_header_is_checked_and_base64_decoded() {
    let mut request = modern_request("tools/call");
    request["params"]["name"] = json!("get_workspace");
    request["params"]["arguments"] = json!({});
    for header in [
        "",
        "Mcp-Name: list_workspaces\r\n",
        "Mcp-Name: =?base64?invalid!?=\r\n",
    ] {
        let headers =
            format!("MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/call\r\n{header}");
        let (status, body) = exchange("POST", &headers, &request.to_string());
        assert_eq!(status, 400);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["error"]["code"],
            -32020
        );
    }
    let (status, body) = exchange("POST", "MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/call\r\nMcp-Name: =?base64?Z2V0X3dvcmtzcGFjZQ==?=\r\n", &request.to_string());
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["result"]["isError"],
        true
    );
}

#[test]
fn http_missing_modern_metadata_and_unknown_method_return_errors() {
    let mut request = modern_request("tools/list");
    let (status, body) = exchange("POST", "", &request.to_string());
    assert_eq!(status, 400);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["error"]["code"],
        -32020
    );
    request["params"]["_meta"]
        .as_object_mut()
        .unwrap()
        .remove("io.modelcontextprotocol/clientCapabilities");
    let (status, body) = exchange(
        "POST",
        "MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/list\r\n",
        &request.to_string(),
    );
    assert_eq!(status, 400);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["error"]["code"],
        -32602
    );
    let (status, body) = exchange(
        "POST",
        "MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: prompts/list\r\n",
        &modern_request("prompts/list").to_string(),
    );
    assert_eq!(status, 404);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["error"]["code"],
        -32601
    );
}

#[test]
fn http_chunked_requests_work_without_content_length() {
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let raw = format!("POST /mcp/test-token HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n", body.len(), body);
    let (status, body) = exchange_raw(&raw);
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["result"],
        json!({})
    );
}

#[test]
fn http_rejects_bad_token_and_keeps_health_available() {
    assert_eq!(
        exchange_raw("GET /mcp/wrong/health HTTP/1.1\r\nHost: localhost\r\n\r\n").0,
        404
    );
    let (status, body) =
        exchange_raw("GET /mcp/test-token/health HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(status, 200);
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["ok"], true);
}

#[test]
fn http_invalid_json_and_rpc_version_return_standard_errors() {
    for (body, code) in [
        ("{", -32700),
        (r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#, -32600),
    ] {
        let (status, body) = exchange("POST", "", body);
        assert_eq!(status, 400);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["error"]["code"],
            code
        );
    }
}

#[test]
fn http_march_2025_batches_skip_notifications() {
    let (status, body) = exchange(
        "POST",
        "MCP-Protocol-Version: 2025-03-26\r\n",
        r#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/initialized"},{"jsonrpc":"2.0","id":2,"method":"tools/list"}]"#,
    );
    assert_eq!(status, 200);
    let responses: Vec<Value> = serde_json::from_str(&body).unwrap();
    assert_eq!(responses.len(), 2);
    assert_eq!(responses[0]["id"], 1);
    assert_eq!(
        responses[1]["result"]["tools"].as_array().unwrap().len(),
        16
    );
    let (status, body) = exchange(
        "POST",
        "MCP-Protocol-Version: 2025-03-26\r\n",
        r#"[{"jsonrpc":"2.0","method":"notifications/initialized"}]"#,
    );
    assert_eq!(status, 202);
    assert!(body.is_empty());
}
