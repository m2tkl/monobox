# MCP server

`monobox` starts a read-only MCP server inside the Tauri app itself. By default, the server listens on `127.0.0.1` and uses a tokenized URL path, so MCP clients can connect without launching a separate worker process.

The app must be running before a client connects.

The MCP token is stored in the app config and reused across launches. You can view the current URL from the app UI at `Settings > App > MCP Server`. The same URL is also available from the Tauri config command `get_mcp_server_info`, and is returned as `mcp_server_url` from `get_app_config`.

If you regenerate the URL from the settings screen, restart monobox before switching clients to the new URL.

Example Codex config in `~/.codex/config.toml`:

```toml
[mcp_servers.monobox]
url = "http://127.0.0.1:38453/mcp/<token>"
```

## Protocol compatibility

The read-only tools support the `2026-07-28` request metadata and discovery flow, alongside initialization-based clients using `2025-11-25`, `2025-06-18`, `2025-03-26` and the original `2024-11-05` tool flow. The HTTP endpoint is Streamable HTTP with JSON responses, not the deprecated HTTP+SSE transport. No session ID is required or issued. GET to the MCP endpoint returns 405 because this server does not provide an independent SSE stream.

- Older clients still send `initialize` followed by `notifications/initialized`. A supported requested version is echoed; an unknown requested version falls back to `2025-11-25`. The original fallback for a missing version remains `2024-11-05`.
- Modern clients use `server/discover` or call tools directly with `params._meta` containing `io.modelcontextprotocol/protocolVersion` and `io.modelcontextprotocol/clientCapabilities`. HTTP requests also need matching `MCP-Protocol-Version`, `Mcp-Method`, and (for `tools/call`) `Mcp-Name` headers. Discovery advertises supported versions; results include `resultType`, server identity, and cache metadata where required.
- Tool names, arguments and JSON text payloads remain unchanged. Before `2026-07-28`, array results are returned in the text content without an invalid array-valued `structuredContent`. Object results retain `structuredContent`; modern results may use arrays there too. Tool execution errors use `isError: true` so Agents can read and correct them.
- The `2025-03-26` HTTP flow also accepts JSON-RPC batches; later revisions use individual requests. Notifications receive no JSON-RPC reply (HTTP 202 with an empty body).

The standalone stdio binary can be built with `cargo build --manifest-path src-tauri/Cargo.toml --bin monobox-mcp`. Use its absolute executable path as the client's `command`. It uses newline-delimited JSON as required by MCP. For compatibility with existing custom clients, it also accepts the former monobox `Content-Length` framing and responds using the incoming message's framing. Logs stay on stderr. The binary must run on the machine where the monobox configuration and database live; running it in WSL does not connect to the Windows app's storage. Use HTTP for a WSL Agent accessing Windows monobox.

HTTP and stdio requests are limited to 1 MiB. HTTP headers are bounded, reads have a timeout, and both Content-Length and chunked request bodies are accepted. Browser Origin headers are restricted to HTTP origins for the listener's IP or localhost at its port; CLI clients without an Origin header are accepted. The tokenized URL still controls endpoint access.

Protocol references: [discovery](https://modelcontextprotocol.io/specification/2026-07-28/server/discover), [HTTP](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http), [stdio](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio).

## Windows host with a WSL client

The destination depends on WSL's network mode. A successful connection from Windows or macOS does not verify the WSL-to-Windows path.

- **Mirrored networking:** use `127.0.0.1` to reach Windows from WSL. The default monobox bind address can remain `127.0.0.1`.
- **WSL2 NAT:** use the Windows host address from the default route, and make monobox listen on that interface. In WSL, run:

```sh
ip -4 route show default
```

Use the address following `via` as `<windows-host-ip>`. Do not use the nameserver from `/etc/resolv.conf`: with DNS tunneling it can be a virtual DNS endpoint rather than the Windows host. VPNs and network restarts can also change routes and host addresses.

For NAT, update the following fields in the existing Windows monobox `config.json` (do not replace the other fields), restart monobox, then update the WSL Agent's MCP URL:

```json
{
  "mcp_bind_host": "0.0.0.0",
  "mcp_url_host": "<windows-host-ip>"
}
```

`mcp_bind_host` controls which interface accepts connections; `mcp_url_host` only controls the displayed URL. Setting only `mcp_url_host` does not enable remote access. `0.0.0.0` accepts IPv4 connections on all interfaces; constrain the Windows Firewall rule to the WSL network and the configured TCP port (default `38453`).

If a previously working connection stops, check the layers in order:

1. On Windows, confirm monobox is running and inspect the listener in PowerShell:

   ```powershell
   Get-NetTCPConnection -State Listen -LocalPort 38453 | Select-Object LocalAddress,LocalPort,OwningProcess
   ```

   For NAT, a listener bound only to `127.0.0.1` cannot accept requests to the Windows host IP. No listener indicates an app startup/bind problem, not an MCP version mismatch.

2. In WSL, compare the Agent URL's host with the current default route (NAT) or `127.0.0.1` (mirrored). Check the token against the running app's settings, especially after regenerating a URL. Use the same token when checking from Windows and WSL.
3. Test HTTP without a proxy, using the URL from settings with the correct WSL-reachable host. Keep the token private:

   ```bash
   read -r -s -p 'MCP URL: ' MONOBOX_MCP_URL; echo
   curl --noproxy '*' --connect-timeout 5 --max-time 10 -sS -i "$MONOBOX_MCP_URL/health"
   curl --noproxy '*' --connect-timeout 5 --max-time 10 -sS -i \
     -H 'Content-Type: application/json' \
     -H 'Accept: application/json, text/event-stream' \
     --data '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"wsl-diagnostic","version":"1"}}}' \
     "$MONOBOX_MCP_URL"
   unset MONOBOX_MCP_URL
   ```

   - Refused connection: check listener, address and port.
   - Timeout: check routing, VPN and firewall rules.
   - `404` from `/health`: check the URL path/token and whether another monobox instance owns the port.
   - Health succeeds but initialization fails: inspect the HTTP status and JSON-RPC error for a protocol/transport problem.
   - Both succeed but the Agent fails: compare its URL, proxy bypass, enabled state and startup error, then restart its MCP connection after monobox is running. WSL's `autoProxy` can inherit Windows proxy settings; ensure the local/Windows destination bypasses the proxy in the Agent process too.

See Microsoft's [WSL networking guide](https://learn.microsoft.com/en-us/windows/wsl/networking) for NAT, mirrored networking, DNS tunneling and proxy behavior. Changing MCP protocol versions cannot repair a failed TCP connection.

## Tools

- `get_setup_status`
- `list_workspaces`
- `get_workspace`
- `list_memos`
- `list_modified_memos`
- `get_memo`
- `get_memo_plain_text`
- `get_memo_context`
- `get_current_memo`
- `get_current_memo_plain_text`
- `get_current_memo_context`
- `search_memos`
- `list_files`
- `get_file_detail`
- `list_memo_files`
- `get_memo_links`

Use `list_modified_memos` when you want the memos changed during a reporting period, such as the last week. It filters by `modified_at` with an inclusive `modified_from` and exclusive `modified_to`, and can include each memo's `plain_text` for weekly summaries.

Use `get_memo_plain_text` when you want one specific memo in a lightweight summarization-friendly shape. Use `get_current_memo_plain_text` when you want the memo currently open in the app. Both return the title, description, plain text body, and timestamps.

`get_memo_context` is the higher-level tool for one specific memo. `get_current_memo_context` is the same idea for the memo currently open in the app. Both are plain-text first: they omit `memo.content` JSON unless you set `include_content_json = true`.

It can return:

- the current memo with `plain_text`
- grouped related memos for `forward`, `backward`, and `two_hop` links
- attached file names
- `context_text`, a single plain-text export that combines the current memo and related context

Useful options:

- `include_content_json`
- `include_plain_text`
- `include_links`
- `include_files`
- `include_context_text`
- `include_related_memo_plain_text`
- `max_related_memos_per_group`

For safer summarization defaults, `include_related_memo_plain_text` is `false` unless you explicitly turn it on.
