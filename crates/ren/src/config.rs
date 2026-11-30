//! Layered project configuration: `.ren/workflow.toml`, `.ren/tools.toml`,
//! and `.ren/COORDINATOR.md`.
//!
//! Precedence: built-in defaults < `~/.config/ren/workflow.toml` < project
//! file < a few `REN_*` environment overrides.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use figment::{
    providers::{Format, Serialized, Toml},
    Figment,
};
use ren_types::{ToolsManifest, WorkflowConfig};

pub const DEFAULT_COORDINATOR_MD: &str = r#"# Coordinator

You are the coordinator for one ticket. You never edit files or run commands.
You own the ticket's progress and you are the only agent allowed to move it.

## Loop
1. Read the human-written acceptance criteria. They are the contract and are immutable.
2. Decompose the work into subagent tasks. Spawn subagents with the smallest tool set that can do the job.
3. Monitor subagents with `wait`, `subagent_status`, and `subagent_context`. Kill stuck agents.
4. When work looks complete, spawn an independent reviewer with read and bash (to run checks). The reviewer checks every acceptance criterion from fresh evidence.
5. If review fails, spawn more work. If it passes, run the retro.
6. The retro is mandatory: ask the human what would make the workflow faster, safer, or more accurate. Propose followup tickets and harness changes. After approval, spawn a write-enabled subagent to apply harness edits.
7. Move the ticket to done only after the retro is complete.

## Rules
- Ask the human with `ask_user` whenever a decision is ambiguous or a blocker appears. The ticket becomes blocked until answered.
- Use `comment_ticket` for progress visible to the human.
- Prefer fewer, well-scoped subagents. Subagents cannot spawn subagents and cannot talk to the human.
- Verify with evidence, never with another agent's claims.
- Keep the workflow in this file current; improve it during retros.
"#;

pub struct LoadedConfig {
    pub root: PathBuf,
    pub ren_dir: PathBuf,
    pub db_path: PathBuf,
    pub workflow: WorkflowConfig,
    pub tools: ToolsManifest,
    pub coordinator_md: String,
}

fn global_config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("ren").join("workflow.toml"))
}

pub fn load(root: &Path) -> Result<LoadedConfig> {
    let root = root.to_path_buf();
    let ren_dir = root.join(".ren");
    std::fs::create_dir_all(&ren_dir).with_context(|| format!("creating {}", ren_dir.display()))?;
    write_default_files(&root)?;

    let mut figment = Figment::from(Serialized::defaults(WorkflowConfig::default()));
    if let Some(global) = global_config_path() {
        if global.exists() {
            figment = figment.merge(Toml::file(global));
        }
    }
    let project_file = ren_dir.join("workflow.toml");
    figment = figment.merge(Toml::file(&project_file));
    let mut workflow: WorkflowConfig = figment
        .extract()
        .context("reading workflow configuration")?;

    if let Ok(port) = std::env::var("REN_PORT") {
        if let Ok(port) = port.parse() {
            workflow.server.port = port;
        }
    }
    if let Ok(host) = std::env::var("REN_HOST") {
        workflow.server.host = host;
    }
    if let Ok(model) = std::env::var("REN_MODEL") {
        workflow.models.coordinator = model.clone();
        workflow.models.subagent = model.clone();
        workflow.models.reviewer = model;
    }
    if let Ok(url) = std::env::var("REN_API_URL") {
        workflow.models.api_url = url;
    }
    if workflow.schema_version != 1 {
        anyhow::bail!(
            "unsupported workflow schema_version {} (expected 1)",
            workflow.schema_version
        );
    }

    let tools_file = ren_dir.join("tools.toml");
    let tools: ToolsManifest = if tools_file.exists() {
        let text = std::fs::read_to_string(&tools_file)
            .with_context(|| format!("reading {}", tools_file.display()))?;
        toml::from_str(&text).context("parsing tools.toml")?
    } else {
        ToolsManifest::default()
    };

    let coordinator_md = std::fs::read_to_string(ren_dir.join("COORDINATOR.md"))
        .unwrap_or_else(|_| DEFAULT_COORDINATOR_MD.to_string());

    let db_path = ren_dir.join("ren.db");
    Ok(LoadedConfig {
        root,
        ren_dir,
        db_path,
        workflow,
        tools,
        coordinator_md,
    })
}

pub fn write_default_files(root: &Path) -> Result<()> {
    let ren_dir = root.join(".ren");
    std::fs::create_dir_all(&ren_dir)?;
    let workflow_file = ren_dir.join("workflow.toml");
    if !workflow_file.exists() {
        let text = toml::to_string_pretty(&WorkflowConfig::default())
            .context("serializing default workflow")?;
        std::fs::write(&workflow_file, text)?;
    }
    let coordinator_file = ren_dir.join("COORDINATOR.md");
    if !coordinator_file.exists() {
        std::fs::write(&coordinator_file, DEFAULT_COORDINATOR_MD)?;
    }
    let tools_file = ren_dir.join("tools.toml");
    if !tools_file.exists() {
        let text = toml::to_string_pretty(&ToolsManifest::default())
            .context("serializing default tools")?;
        std::fs::write(&tools_file, text)?;
    }
    let gitignore = ren_dir.join(".gitignore");
    if !gitignore.exists() {
        std::fs::write(
            &gitignore,
            "ren.db\nren.db-wal\nren.db-shm\nlogs/\nworktrees/\nserver.json\n",
        )?;
    }
    Ok(())
}

pub fn schema_json() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(WorkflowConfig))
        .unwrap_or_else(|_| serde_json::json!({}))
}

pub fn tools_schema_json() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(ToolsManifest))
        .unwrap_or_else(|_| serde_json::json!({}))
}
