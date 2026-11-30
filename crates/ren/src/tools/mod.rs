//! Tool interface, registry, scope enforcement, and MCP integration.
//!
//! Builtin tools are in-process. `bash` and MCP servers spawn child processes.
//! Every filesystem path flows through `scope` before it is touched.

pub mod bash;
pub mod builtin;
pub mod mcp;
pub mod scope;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use ren_types::AcceptanceCriterion;
use serde_json::Value;

use crate::llm::ToolSchema;

pub use mcp::{connect_all, McpManager};
pub use scope::{ChangeBudget, Scope};

#[derive(Clone)]
pub struct ToolContext {
    pub root: PathBuf,
    pub ticket_id: Option<i64>,
    pub agent_id: Option<i64>,
    pub scope: Option<Arc<Scope>>,
    pub budget: Option<Arc<ChangeBudget>>,
    pub max_result_chars: usize,
    pub bash_timeout_s: u64,
    pub bash_allow: Vec<String>,
    pub criteria: Vec<AcceptanceCriterion>,
}

impl ToolContext {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            ticket_id: None,
            agent_id: None,
            scope: None,
            budget: None,
            max_result_chars: 8_000,
            bash_timeout_s: 60,
            bash_allow: Vec::new(),
            criteria: Vec::new(),
        }
    }
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    fn parameters(&self) -> Value;
    fn parallel_safe(&self) -> bool {
        true
    }
    fn resource(&self, _args: &Value) -> Option<String> {
        None
    }
    async fn execute(&self, args: Value, ctx: &ToolContext) -> Result<String>;

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: self.name().to_string(),
            description: self.description().to_string(),
            parameters: self.parameters(),
        }
    }
}

#[derive(Default, Clone)]
pub struct ToolRegistry {
    tools: HashMap<String, Arc<dyn Tool>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, tool: Arc<dyn Tool>) {
        self.tools.insert(tool.name().to_string(), tool);
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(name).cloned()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.tools.contains_key(name)
    }

    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = self.tools.keys().cloned().collect();
        names.sort();
        names
    }

    pub fn schemas(&self, allowed: &[String]) -> Vec<ToolSchema> {
        let names = if allowed.is_empty() {
            self.names()
        } else {
            allowed.to_vec()
        };
        names
            .into_iter()
            .filter_map(|name| self.tools.get(&name).map(|tool| tool.schema()))
            .collect()
    }

    pub fn builtin(bash_allow: Vec<String>) -> Self {
        let mut registry = Self::new();
        for tool in builtin::all_tools() {
            registry.insert(tool);
        }
        registry.insert(Arc::new(bash::BashTool::new(bash_allow)));
        registry
    }
}

pub fn truncate_result(text: String, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text;
    }
    let half = max_chars / 2;
    let head: String = text.chars().take(half).collect();
    let tail: String = text
        .chars()
        .rev()
        .take(max_chars - half)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    format!(
        "{head}\n... ({} chars cut) ...\n{tail}",
        text.chars().count() - max_chars
    )
}
