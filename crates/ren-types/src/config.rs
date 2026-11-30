//! Configuration shapes shared by the server, CLI, and schema export.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMode {
    #[default]
    Shared,
    Worktree,
}

fn schema_version() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct WorkflowConfig {
    pub schema_version: u32,
    pub server: ServerConfig,
    pub workspace: WorkspaceConfig,
    pub models: ModelsConfig,
    pub limits: LimitsConfig,
    pub bash: BashConfig,
}

impl Default for WorkflowConfig {
    fn default() -> Self {
        Self {
            schema_version: schema_version(),
            server: ServerConfig::default(),
            workspace: WorkspaceConfig::default(),
            models: ModelsConfig::default(),
            limits: LimitsConfig::default(),
            bash: BashConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub open_browser: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port: 0,
            open_browser: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct WorkspaceConfig {
    pub mode: WorkspaceMode,
    pub worktree_root: Option<String>,
}

impl Default for WorkspaceConfig {
    fn default() -> Self {
        Self {
            mode: WorkspaceMode::Shared,
            worktree_root: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ModelsConfig {
    pub coordinator: String,
    pub subagent: String,
    pub reviewer: String,
    pub api_url: String,
    pub temperature: f32,
}

impl Default for ModelsConfig {
    fn default() -> Self {
        Self {
            coordinator: "deepseek/deepseek-v4.1-flash".to_string(),
            subagent: "deepseek/deepseek-v4.1-flash".to_string(),
            reviewer: "deepseek/deepseek-v4.1-flash".to_string(),
            api_url: "https://openrouter.ai/api/v1/chat/completions".to_string(),
            temperature: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct LimitsConfig {
    pub max_concurrent_tickets: usize,
    pub max_parallel_subagents: usize,
    pub max_changed_lines: usize,
    pub max_subagent_seconds: u64,
    pub max_turns: usize,
    pub tool_result_max_chars: usize,
    pub bash_timeout_s: u64,
    pub default_timer_secs: u64,
    pub max_timer_secs: u64,
}

impl Default for LimitsConfig {
    fn default() -> Self {
        Self {
            max_concurrent_tickets: 1,
            max_parallel_subagents: 4,
            max_changed_lines: 399,
            max_subagent_seconds: 900,
            max_turns: 40,
            tool_result_max_chars: 8_000,
            bash_timeout_s: 60,
            default_timer_secs: 10,
            max_timer_secs: 120,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct BashConfig {
    pub allow: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ToolsManifest {
    pub schema_version: u32,
    pub servers: Vec<McpServerConfig>,
}

impl Default for ToolsManifest {
    fn default() -> Self {
        Self {
            schema_version: schema_version(),
            servers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct McpServerConfig {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub tools: Option<Vec<String>>,
    pub parallel: bool,
}
