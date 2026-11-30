//! Ren: a human-first kanban board with a coordinator agent.

pub mod agent;
pub mod cli;
pub mod config;
pub mod llm;
pub mod server;
pub mod store;
pub mod tools;
pub mod trace;

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
