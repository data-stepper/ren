//! Bash tool.

use std::process::Stdio;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::process::Command;

use crate::tools::{truncate_result, Tool, ToolContext};

pub struct BashTool {
    allow: Vec<String>,
}

impl BashTool {
    pub fn new(allow: Vec<String>) -> Self {
        Self { allow }
    }

    pub fn allow(&self) -> &[String] {
        &self.allow
    }
}

fn command_allowed(command: &str, allow: &[String]) -> bool {
    let command = command.trim();
    if command.is_empty() {
        return false;
    }
    let first = command.split_whitespace().next().unwrap_or("");
    allow.iter().any(|entry| {
        let entry = entry.trim();
        if entry.is_empty() {
            return false;
        }
        entry == command
            || entry == first
            || command
                .strip_prefix(entry)
                .map(|rest| rest.starts_with(' ') || rest.starts_with('\t'))
                .unwrap_or(false)
    })
}

#[async_trait]
impl Tool for BashTool {
    fn name(&self) -> &str {
        "bash"
    }

    fn description(&self) -> &str {
        "Run a shell command in the workspace and return its output."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": { "command": { "type": "string" } },
            "required": ["command"]
        })
    }

    fn parallel_safe(&self) -> bool {
        false
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> Result<String> {
        let command = args
            .get("command")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("missing required string parameter `command`"))?;

        let allow = if ctx.bash_allow.is_empty() {
            &self.allow
        } else {
            &ctx.bash_allow
        };
        if !allow.is_empty() && !command_allowed(command, allow) {
            bail!("bash command is not allowed by policy: `{command}`");
        }

        let cwd = ctx
            .scope
            .as_ref()
            .map(|scope| scope.root.clone())
            .unwrap_or_else(|| ctx.root.clone());

        let mut command_builder = Command::new("sh");
        command_builder
            .arg("-c")
            .arg(command)
            .current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let child = command_builder
            .spawn()
            .with_context(|| format!("failed to spawn bash command: {command}"))?;

        let timeout_s = ctx.bash_timeout_s;
        let output = if timeout_s == 0 {
            child
                .wait_with_output()
                .await
                .context("failed to wait for bash command")?
        } else {
            match tokio::time::timeout(Duration::from_secs(timeout_s), child.wait_with_output())
                .await
            {
                Ok(result) => result.context("failed to wait for bash command")?,
                Err(_) => bail!("bash command timed out after {timeout_s}s"),
            }
        };

        let mut combined = String::new();
        combined.push_str(&String::from_utf8_lossy(&output.stdout));
        combined.push_str(&String::from_utf8_lossy(&output.stderr));

        let code = output
            .status
            .code()
            .map(|code| code.to_string())
            .unwrap_or_else(|| "signal".to_string());
        let text = if combined.is_empty() {
            format!("exit code: {code}")
        } else {
            format!("exit code: {code}\n{combined}")
        };

        Ok(truncate_result(text, ctx.max_result_chars))
    }
}
