//! Minimal MCP stdio JSON-RPC client.
//!
//! Servers speak newline-delimited JSON over stdin/stdout. A connection is
//! guarded by an async mutex because requests and responses are correlated by
//! an incrementing id per process.

use std::process::Stdio;
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use ren_types::{McpServerConfig, ToolsManifest};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;

use crate::tools::{Tool, ToolContext};

const PROTOCOL_VERSION: &str = "2024-11-05";

struct McpConnection {
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
    _child: Child,
}

impl McpConnection {
    async fn send(&mut self, message: &Value) -> Result<()> {
        let mut line = serde_json::to_string(message)?;
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .await
            .context("failed to write to MCP server")?;
        self.stdin
            .flush()
            .await
            .context("failed to flush MCP server stdin")?;
        Ok(())
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))
        .await?;

        let mut buffer = String::new();
        loop {
            buffer.clear();
            let read = self
                .stdout
                .read_line(&mut buffer)
                .await
                .context("failed to read from MCP server")?;
            if read == 0 {
                bail!("MCP server closed stdout while waiting for `{method}`");
            }
            let line = buffer.trim();
            if line.is_empty() {
                continue;
            }
            let value: Value = match serde_json::from_str(line) {
                Ok(value) => value,
                Err(_) => continue,
            };
            if value.get("id").and_then(Value::as_i64) != Some(id) {
                continue;
            }
            if let Some(error) = value.get("error") {
                bail!("MCP request `{method}` failed: {error}");
            }
            return Ok(value.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    async fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        self.send(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))
        .await
    }
}

/// Keeps MCP server processes alive for as long as the manager (or one of its
/// tools) is held.
pub struct McpManager {
    connections: Vec<Arc<Mutex<McpConnection>>>,
}

impl McpManager {
    pub fn server_count(&self) -> usize {
        self.connections.len()
    }

    pub fn is_empty(&self) -> bool {
        self.connections.is_empty()
    }
}

struct McpTool {
    server: String,
    name: String,
    description: String,
    input_schema: Value,
    parallel: bool,
    connection: Arc<Mutex<McpConnection>>,
}

#[async_trait]
impl Tool for McpTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters(&self) -> Value {
        self.input_schema.clone()
    }

    fn parallel_safe(&self) -> bool {
        self.parallel
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> Result<String> {
        let mut connection = self.connection.lock().await;
        let result = connection
            .request(
                "tools/call",
                json!({ "name": self.name, "arguments": args }),
            )
            .await
            .with_context(|| {
                format!(
                    "MCP tool `{}` on server `{}` failed",
                    self.name, self.server
                )
            })?;

        let mut texts = Vec::new();
        if let Some(content) = result.get("content").and_then(Value::as_array) {
            for item in content {
                if item.get("type").and_then(Value::as_str) == Some("text") {
                    if let Some(text) = item.get("text").and_then(Value::as_str) {
                        texts.push(text.to_string());
                    }
                }
            }
        }
        let joined = texts.join("\n");

        if result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            bail!(
                "MCP tool `{}` on server `{}` returned an error: {joined}",
                self.name,
                self.server
            );
        }

        let _ = ctx;
        Ok(joined)
    }
}

async fn connect_server(server: &McpServerConfig) -> Result<(McpConnection, Vec<Value>)> {
    if server.command.trim().is_empty() {
        bail!("MCP server `{}` has an empty command", server.name);
    }

    let mut command = Command::new(&server.command);
    command
        .args(&server.args)
        .envs(&server.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    let mut child = command
        .spawn()
        .with_context(|| format!("failed to spawn MCP server `{}`", server.name))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow!("MCP server `{}` has no stdin", server.name))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("MCP server `{}` has no stdout", server.name))?;

    let mut connection = McpConnection {
        stdin,
        stdout: BufReader::new(stdout),
        next_id: 0,
        _child: child,
    };

    connection
        .request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "ren", "version": "0.1" }
            }),
        )
        .await
        .with_context(|| format!("MCP initialize failed for `{}`", server.name))?;
    connection
        .notify("notifications/initialized", json!({}))
        .await?;

    let listed = connection
        .request("tools/list", json!({}))
        .await
        .with_context(|| format!("MCP tools/list failed for `{}`", server.name))?;
    let tools = listed
        .get("tools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    Ok((connection, tools))
}

/// Connect to every configured MCP server, returning the manager that keeps
/// them alive and the tools they advertise.
///
/// Servers that fail to start or initialize are logged and skipped so one bad
/// manifest entry cannot take down the whole registry.
pub async fn connect_all(manifest: &ToolsManifest) -> Result<(McpManager, Vec<Arc<dyn Tool>>)> {
    let mut manager = McpManager {
        connections: Vec::new(),
    };
    let mut tools: Vec<Arc<dyn Tool>> = Vec::new();

    for server in &manifest.servers {
        let (connection, definitions) = match connect_server(server).await {
            Ok(connected) => connected,
            Err(error) => {
                tracing::warn!(
                    server = %server.name,
                    error = %error,
                    "skipping MCP server that failed to start"
                );
                continue;
            }
        };

        let connection = Arc::new(Mutex::new(connection));
        manager.connections.push(connection.clone());

        for definition in definitions {
            let Some(name) = definition.get("name").and_then(Value::as_str) else {
                continue;
            };
            if name.is_empty() {
                continue;
            }
            if let Some(allowed) = &server.tools {
                if !allowed.iter().any(|allowed| allowed == name) {
                    continue;
                }
            }
            let description = definition
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let input_schema = definition
                .get("inputSchema")
                .cloned()
                .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));

            tools.push(Arc::new(McpTool {
                server: server.name.clone(),
                name: name.to_string(),
                description,
                input_schema,
                parallel: server.parallel,
                connection: connection.clone(),
            }));
        }
    }

    Ok((manager, tools))
}
