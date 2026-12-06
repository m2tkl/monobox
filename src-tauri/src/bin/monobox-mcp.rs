use std::fmt;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};

use serde_json::{json, Value};
use tauri_app_lib::mcp::{
    handle_json_rpc_request, handle_rpc_batch, parse_rpc_request, rpc_error_response,
};

const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
const MAX_HEADER_BYTES: usize = 32 * 1024;

#[derive(Debug)]
enum ServerError {
    Io(io::Error),
    Json(serde_json::Error),
    InvalidRequest(String),
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ServerError::Io(err) => write!(f, "I/O error: {}", err),
            ServerError::Json(err) => write!(f, "JSON error: {}", err),
            ServerError::InvalidRequest(message) => write!(f, "Invalid request: {}", message),
        }
    }
}

impl std::error::Error for ServerError {}
impl From<io::Error> for ServerError {
    fn from(err: io::Error) -> Self {
        ServerError::Io(err)
    }
}
impl From<serde_json::Error> for ServerError {
    fn from(err: serde_json::Error) -> Self {
        ServerError::Json(err)
    }
}

#[derive(Clone, Copy)]
enum Framing {
    Newline,
    ContentLength,
}

fn main() {
    if let Err(err) = run() {
        let _ = writeln!(io::stderr(), "{}", err);
        std::process::exit(1);
    }
}

fn run() -> Result<(), ServerError> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    serve(
        &mut BufReader::new(stdin.lock()),
        &mut BufWriter::new(stdout.lock()),
    )
}

fn serve<R: BufRead, W: Write>(reader: &mut R, writer: &mut W) -> Result<(), ServerError> {
    while let Some((message, framing)) = read_frame(reader)? {
        let response = if let Ok(Value::Array(batch)) = serde_json::from_slice::<Value>(&message) {
            handle_rpc_batch(batch)
        } else {
            respond_to_request(&message)
        };
        if let Some(response) = response {
            match framing {
                Framing::Newline => write_message(writer, &response)?,
                Framing::ContentLength => {
                    let body = serde_json::to_vec(&response)?;
                    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
                    writer.write_all(&body)?;
                    writer.flush()?;
                }
            }
        }
    }
    writer.flush()?;
    Ok(())
}

fn respond_to_request(message: &[u8]) -> Option<Value> {
    match parse_rpc_request(message) {
        Ok(request) => {
            let id = request.id.clone();
            match handle_json_rpc_request(request) {
                Ok(Some(result)) => Some(json!({"jsonrpc": "2.0", "id": id, "result": result})),
                Ok(None) => None,
                Err(error) => Some(rpc_error_response(id, error)),
            }
        }
        Err(error) => Some(error),
    }
}

fn bounded_line<R: BufRead>(reader: &mut R, limit: usize) -> Result<String, ServerError> {
    let mut line = String::new();
    reader.take((limit + 1) as u64).read_line(&mut line)?;
    if line.len() > limit {
        return Err(ServerError::InvalidRequest(
            "Message exceeds size limit.".to_string(),
        ));
    }
    Ok(line)
}

fn read_frame<R: BufRead>(reader: &mut R) -> Result<Option<(Vec<u8>, Framing)>, ServerError> {
    let line = loop {
        let line = bounded_line(reader, MAX_MESSAGE_BYTES)?;
        if line.is_empty() {
            return Ok(None);
        }
        if !line.trim().is_empty() {
            break line;
        }
    };
    // Standard MCP is newline-delimited JSON. Accept the old monobox framing
    // too, replying in the same format so existing custom clients keep working.
    if let Some((name, value)) = line.trim_end().split_once(':') {
        if name.eq_ignore_ascii_case("content-length") {
            let length: usize = value
                .trim()
                .parse()
                .map_err(|_| ServerError::InvalidRequest("Invalid Content-Length.".to_string()))?;
            if length > MAX_MESSAGE_BYTES {
                return Err(ServerError::InvalidRequest(
                    "Message exceeds size limit.".to_string(),
                ));
            }
            let mut budget = MAX_HEADER_BYTES;
            loop {
                let header = bounded_line(reader, budget)?;
                if header.is_empty() {
                    return Err(ServerError::InvalidRequest(
                        "Unexpected EOF in message headers.".to_string(),
                    ));
                }
                budget -= header.len();
                if header == "\r\n" || header == "\n" {
                    break;
                }
                if header.to_ascii_lowercase().starts_with("content-length:") {
                    return Err(ServerError::InvalidRequest(
                        "Duplicate Content-Length.".to_string(),
                    ));
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body)?;
            return Ok(Some((body, Framing::ContentLength)));
        }
    }
    Ok(Some((
        line.trim_end_matches(['\r', '\n']).as_bytes().to_vec(),
        Framing::Newline,
    )))
}

#[cfg(test)]
fn read_message<R: BufRead>(reader: &mut R) -> Result<Option<Vec<u8>>, ServerError> {
    Ok(read_frame(reader)?.map(|(body, _)| body))
}

fn write_message<W: Write>(writer: &mut W, payload: &Value) -> Result<(), ServerError> {
    serde_json::to_writer(&mut *writer, payload)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn read_message_parses_content_length_payload() {
        let body = br#"{"jsonrpc":"2.0"}"#;
        let mut input = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
        input.extend_from_slice(body);
        assert_eq!(
            read_message(&mut Cursor::new(input)).unwrap().unwrap(),
            body
        );
    }

    #[test]
    fn read_message_accepts_standard_newline_json() {
        let body = br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let mut input = body.to_vec();
        input.push(b'\n');
        assert_eq!(
            read_message(&mut Cursor::new(input)).unwrap().unwrap(),
            body
        );
    }

    #[test]
    fn write_message_uses_standard_newline_json() {
        let mut output = Vec::new();
        write_message(&mut output, &json!({"jsonrpc":"2.0","id":1,"result":{}})).unwrap();
        assert_eq!(output.last(), Some(&b'\n'));
        serde_json::from_slice::<Value>(&output).expect("one JSON message without framing headers");
    }

    #[test]
    fn stdio_session_handles_initialize_notifications_and_multiple_requests() {
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-11-25\",\"capabilities\":{},\"clientInfo\":{\"name\":\"test\",\"version\":\"1\"}}}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n"
        );
        let mut output = Vec::new();
        serve(&mut Cursor::new(input), &mut output).unwrap();
        let messages: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(messages[1]["id"], 2);
        assert_eq!(messages[1]["result"]["tools"].as_array().unwrap().len(), 16);
    }

    #[test]
    fn stdio_keeps_legacy_response_framing() {
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let input = format!("Content-Length: {}\r\n\r\n{body}", body.len());
        let mut output = Vec::new();
        serve(&mut Cursor::new(input), &mut output).unwrap();
        assert!(output.starts_with(b"Content-Length:"));
        let response: Value =
            serde_json::from_slice(&read_message(&mut Cursor::new(output)).unwrap().unwrap())
                .unwrap();
        assert_eq!(response["result"], json!({}));
    }

    #[test]
    fn stdio_recovers_after_invalid_json_and_accepts_discovery() {
        let request = json!({"jsonrpc":"2.0", "id":9,"method":"server/discover","params":{"_meta":{
            "io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}
        }}});
        let mut output = Vec::new();
        serve(&mut Cursor::new(format!("{{\n{request}\n")), &mut output).unwrap();
        let messages: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(messages[0]["error"]["code"], -32700);
        assert_eq!(messages[1]["id"], 9);
        assert_eq!(messages[1]["result"]["resultType"], "complete");
    }

    #[test]
    fn stdio_rejects_oversized_frames_and_truncated_legacy_input() {
        assert!(read_frame(&mut Cursor::new(format!(
            "Content-Length: {}\r\n\r\n",
            MAX_MESSAGE_BYTES + 1
        )))
        .is_err());
        assert!(read_frame(&mut Cursor::new("Content-Length: 10\r\n\r\n{}")).is_err());
    }
    #[test]
    fn stdio_march_2025_batch_replies_use_newline_framing() {
        let mut output = Vec::new();
        serve(
            &mut Cursor::new("[{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}]\n"),
            &mut output,
        )
        .unwrap();
        let response: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(response[0]["result"], json!({}));
        assert_eq!(output.last(), Some(&b'\n'));
    }
}
