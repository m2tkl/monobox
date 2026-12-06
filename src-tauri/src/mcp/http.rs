//! Bounded HTTP/1.1 transport for the app's read-only MCP endpoint.
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};

use super::protocol::{handle_request_with_version, metadata_version};
use super::{
    parse_rpc_request, rpc_error_response, RpcError, RpcRequest, MCP_PROTOCOL_VERSION,
    SUPPORTED_PROTOCOL_VERSIONS,
};

pub(super) const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
const MAX_HEADER_BYTES: usize = 32 * 1024;

struct HttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn read_line<R: BufRead>(reader: &mut R, limit: usize) -> io::Result<String> {
    let mut line = String::new();
    reader.take((limit + 1) as u64).read_line(&mut line)?;
    if line.len() > limit || !line.ends_with('\n') {
        return Err(invalid("Invalid or oversized HTTP line"));
    }
    Ok(line)
}

fn read_http_request<R: BufRead>(reader: &mut R) -> io::Result<HttpRequest> {
    let line = read_line(reader, MAX_HEADER_BYTES)?;
    let parts: Vec<_> = line.split_whitespace().collect();
    if parts.len() != 3 || !matches!(parts[2], "HTTP/1.0" | "HTTP/1.1") {
        return Err(invalid("Invalid HTTP request line"));
    }
    let method = parts[0].to_string();
    let path = parts[1].to_string();
    let mut headers: HashMap<String, String> = HashMap::new();
    let mut remaining = MAX_HEADER_BYTES.saturating_sub(line.len());
    loop {
        let line = read_line(reader, remaining)?;
        remaining -= line.len();
        if line == "\r\n" || line == "\n" {
            break;
        }
        let (name, value) = line
            .trim_end_matches(['\r', '\n'])
            .split_once(':')
            .ok_or_else(|| invalid("Invalid HTTP header"))?;
        let name = name.to_ascii_lowercase();
        if let Some(existing) = headers.get_mut(&name) {
            // Reject ambiguous framing and routing fields, while allowing list
            // fields such as Accept to be split across multiple header lines.
            if matches!(
                name.as_str(),
                "content-length"
                    | "transfer-encoding"
                    | "origin"
                    | "host"
                    | "content-type"
                    | "mcp-protocol-version"
                    | "mcp-method"
                    | "mcp-name"
            ) {
                return Err(invalid("Duplicate HTTP header"));
            }
            existing.push_str(", ");
            existing.push_str(value.trim());
        } else {
            headers.insert(name, value.trim().to_string());
        }
    }
    let body = if let Some(encoding) = headers.get("transfer-encoding") {
        if !encoding.eq_ignore_ascii_case("chunked") || headers.contains_key("content-length") {
            return Err(invalid("Unsupported or ambiguous HTTP body framing"));
        }
        read_chunked_body(reader)?
    } else {
        let length = headers
            .get("content-length")
            .map(|value| value.parse::<usize>())
            .transpose()
            .map_err(|_| invalid("Invalid Content-Length"))?
            .unwrap_or(0);
        if length > MAX_MESSAGE_BYTES {
            return Err(invalid("MCP request body is too large"));
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body)?;
        body
    };
    Ok(HttpRequest {
        method,
        path,
        headers,
        body,
    })
}

fn read_chunked_body<R: BufRead>(reader: &mut R) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    let mut framing_budget = MAX_HEADER_BYTES;
    loop {
        let line = read_line(reader, framing_budget)?;
        framing_budget -= line.len();
        let size = usize::from_str_radix(line.trim().split(';').next().unwrap_or_default(), 16)
            .map_err(|_| invalid("Invalid HTTP chunk size"))?;
        if size == 0 {
            loop {
                let trailer = read_line(reader, framing_budget)?;
                framing_budget -= trailer.len();
                if trailer == "\r\n" || trailer == "\n" {
                    return Ok(body);
                }
            }
        }
        if size > MAX_MESSAGE_BYTES - body.len() {
            return Err(invalid("MCP request body is too large"));
        }
        let offset = body.len();
        body.resize(offset + size, 0);
        reader.read_exact(&mut body[offset..])?;
        let mut terminator = [0; 2];
        reader.read_exact(&mut terminator)?;
        if terminator != *b"\r\n" {
            return Err(invalid("Invalid HTTP chunk terminator"));
        }
    }
}

fn origin_allowed(origin: &str, address: SocketAddr) -> bool {
    // CLI clients (including WSL) omit Origin. Browser clients must name this
    // listener, not an arbitrary website or the untrusted Host request header.
    let hosts = [
        address.ip().to_string(),
        "127.0.0.1".to_string(),
        "localhost".to_string(),
        "::1".to_string(),
    ];
    hosts.iter().any(|host| {
        let host = if host.contains(':') {
            format!("[{host}]")
        } else {
            host.clone()
        };
        origin == format!("http://{host}:{}", address.port())
            || (address.port() == 80 && origin == format!("http://{host}"))
    })
}

fn decode_name_header(value: &str) -> Option<String> {
    if let Some(encoded) = value
        .strip_prefix("=?base64?")
        .and_then(|value| value.strip_suffix("?="))
    {
        String::from_utf8(STANDARD.decode(encoded).ok()?).ok()
    } else if value
        .bytes()
        .all(|byte| (0x20..=0x7e).contains(&byte) || byte == b'\t')
    {
        Some(value.to_string())
    } else {
        None
    }
}

fn validate_modern_headers(
    request: &RpcRequest,
    headers: &HashMap<String, String>,
) -> Result<bool, RpcError> {
    let version = headers.get("mcp-protocol-version").map(String::as_str);
    let meta = metadata_version(request);
    let modern = meta.is_some()
        || version.is_some_and(|version| !SUPPORTED_PROTOCOL_VERSIONS[1..].contains(&version));
    if !modern || request.id.is_none() {
        return Ok(modern);
    }
    let mismatch = || RpcError::new(-32020, "Missing or mismatched MCP request metadata headers");
    if version.is_none()
        || version != meta.and_then(Value::as_str)
        || headers.get("mcp-method").map(String::as_str) != Some(request.method.as_str())
    {
        return Err(mismatch());
    }
    let name_key = match request.method.as_str() {
        "tools/call" | "prompts/get" => Some("name"),
        "resources/read" => Some("uri"),
        _ => None,
    };
    if let Some(key) = name_key {
        let expected = request
            .params
            .as_ref()
            .and_then(|params| params.get(key))
            .and_then(Value::as_str);
        let actual = headers
            .get("mcp-name")
            .and_then(|value| decode_name_header(value));
        if expected.is_none() || actual.as_deref() != expected {
            return Err(mismatch());
        }
    }
    Ok(true)
}

pub(super) fn handle_http_connection(mut stream: TcpStream, token: &str) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let http = match read_http_request(&mut reader) {
        Ok(request) => request,
        Err(_) => {
            return write_http_json(
                &mut stream,
                400,
                &rpc_error_response(None, RpcError::new(-32600, "Invalid HTTP request")),
            )
        }
    };
    if http.path != format!("/mcp/{token}") && http.path != format!("/mcp/{token}/health") {
        return write_http_text(&mut stream, 404, "Not Found");
    }
    if let Some(origin) = http.headers.get("origin") {
        if !origin_allowed(origin, stream.local_addr()?) {
            return write_http_text(&mut stream, 403, "Forbidden Origin");
        }
    }
    if http.path.ends_with("/health") && http.method == "GET" {
        return write_http_json(
            &mut stream,
            200,
            &json!({
                "ok": true, "protocolVersion": MCP_PROTOCOL_VERSION,
                "supportedVersions": SUPPORTED_PROTOCOL_VERSIONS
            }),
        );
    }
    if http.method != "POST" {
        return write_http_text(&mut stream, 405, "Method Not Allowed");
    }
    if http.path.ends_with("/health") {
        return write_http_text(&mut stream, 404, "Not Found");
    }
    if http
        .headers
        .get("content-type")
        .is_some_and(|content_type| {
            !content_type
                .split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .eq_ignore_ascii_case("application/json")
        })
    {
        return write_http_text(&mut stream, 415, "Expected application/json");
    }
    if let Ok(Value::Array(batch)) = serde_json::from_slice::<Value>(&http.body) {
        let version = http
            .headers
            .get("mcp-protocol-version")
            .map(String::as_str)
            .unwrap_or("2025-03-26");
        if version != "2025-03-26" {
            return write_http_json(
                &mut stream,
                400,
                &rpc_error_response(
                    None,
                    RpcError::new(-32600, "Batching is only supported for protocol 2025-03-26"),
                ),
            );
        }
        return match super::handle_rpc_batch(batch) {
            Some(response) => write_http_json(&mut stream, 200, &response),
            None => write_http_text(&mut stream, 202, ""),
        };
    }
    let request = match parse_rpc_request(&http.body) {
        Ok(request) => request,
        Err(error) => return write_http_json(&mut stream, 400, &error),
    };
    let id = request.id.clone();
    let modern = match validate_modern_headers(&request, &http.headers) {
        Ok(modern) => modern,
        Err(error) => return write_http_json(&mut stream, 400, &rpc_error_response(id, error)),
    };
    match handle_request_with_version(
        request,
        http.headers.get("mcp-protocol-version").map(String::as_str),
    ) {
        Ok(Some(result)) => write_http_json(
            &mut stream,
            200,
            &json!({"jsonrpc": "2.0", "id": id, "result": result}),
        ),
        Ok(None) => write_http_text(&mut stream, 202, ""),
        Err(error) => {
            let status = match error.code {
                -32022 | -32020 | -32600 => 400,
                -32602 if modern => 400,
                -32601 if modern => 404,
                _ => 200,
            };
            write_http_json(&mut stream, status, &rpc_error_response(id, error))
        }
    }
}

fn write_http_json(stream: &mut TcpStream, status: u16, body: &Value) -> io::Result<()> {
    write_http_response(
        stream,
        status,
        "application/json",
        &serde_json::to_vec(body)?,
    )
}

fn write_http_text(stream: &mut TcpStream, status: u16, body: &str) -> io::Result<()> {
    write_http_response(stream, status, "text/plain; charset=utf-8", body.as_bytes())
}

fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> io::Result<()> {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        415 => "Unsupported Media Type",
        _ => "Internal Server Error",
    };
    let allow = if status == 405 { "Allow: POST\r\n" } else { "" };
    write!(stream, "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n{allow}Connection: close\r\n\r\n", body.len())?;
    stream.write_all(body)?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn repeated_accept_headers_do_not_break_existing_http_clients() {
        let request = b"GET /mcp/test/health HTTP/1.1\r\nHost: localhost\r\nAccept: application/json\r\nAccept: text/event-stream\r\n\r\n";
        let parsed = read_http_request(&mut Cursor::new(request)).unwrap();
        assert_eq!(
            parsed.headers["accept"],
            "application/json, text/event-stream"
        );
    }

    #[test]
    fn ambiguous_framing_and_oversized_requests_are_rejected() {
        for headers in [
            "Content-Length: 0\r\nContent-Length: 1\r\n",
            "Content-Length: 0\r\nTransfer-Encoding: chunked\r\n",
            "Content-Length: 1048577\r\n",
        ] {
            let input = format!("POST /mcp/test HTTP/1.1\r\nHost: localhost\r\n{headers}\r\n");
            assert!(read_http_request(&mut Cursor::new(input)).is_err());
        }
    }
}
