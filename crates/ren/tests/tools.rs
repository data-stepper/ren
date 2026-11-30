use std::path::Path;
use std::sync::Arc;

use ren::tools::bash::BashTool;
use ren::tools::builtin;
use ren::tools::mcp::connect_all;
use ren::tools::scope::is_log;
use ren::tools::{ChangeBudget, Scope, Tool, ToolContext};
use ren_types::{McpServerConfig, ToolsManifest};
use serde_json::json;
use tempfile::TempDir;

fn tool(name: &str) -> Arc<dyn Tool> {
    builtin::all_tools()
        .into_iter()
        .find(|tool| tool.name() == name)
        .unwrap_or_else(|| panic!("missing builtin tool {name}"))
}

fn ctx_with(root: &Path) -> ToolContext {
    let mut ctx = ToolContext::new(root.to_path_buf());
    ctx.scope = Some(Arc::new(Scope::new(root.to_path_buf())));
    ctx
}

#[test]
fn scope_rejects_escapes_and_allows_inside() {
    let temp = TempDir::new().unwrap();
    let canonical_root = std::fs::canonicalize(temp.path()).unwrap();
    let scope = Scope::new(temp.path().to_path_buf());

    let inside = scope.resolve("src/nested/file.rs").unwrap();
    assert!(inside.starts_with(&canonical_root));
    assert!(scope.resolve(".").unwrap().starts_with(&canonical_root));

    let absolute_inside = canonical_root.join("absolute.txt");
    assert!(scope.resolve(absolute_inside.to_str().unwrap()).is_ok());

    assert!(scope.resolve("../escape.txt").is_err());
    assert!(scope.resolve("src/../../escape.txt").is_err());

    let outside = temp.path().parent().unwrap().join("outside.txt");
    assert!(scope.resolve(outside.to_str().unwrap()).is_err());
    assert!(scope.resolve(".git/config").is_err());
}

#[test]
fn scope_allowed_paths_and_read_only() {
    let temp = TempDir::new().unwrap();
    let canonical_root = std::fs::canonicalize(temp.path()).unwrap();
    let mut scope = Scope::new(temp.path().to_path_buf());
    scope.allow(temp.path().join("src"));

    assert!(scope.resolve("src/main.rs").is_ok());
    assert!(scope.resolve("other/main.rs").is_err());

    let read_only = Scope::read_only(temp.path().to_path_buf());
    assert!(read_only
        .check_write(&canonical_root.join("file.txt"))
        .is_err());
}

#[test]
fn log_paths_are_exempt() {
    assert!(is_log(Path::new("target/debug/app")));
    assert!(is_log(Path::new(".ren/state.json")));
    assert!(is_log(Path::new("logs/app.log")));
    assert!(is_log(Path::new("events.jsonl")));
    assert!(is_log(Path::new("Cargo.lock")));
    assert!(!is_log(Path::new("src/main.rs")));
}

#[tokio::test]
async fn read_write_edit_roundtrip() {
    let temp = TempDir::new().unwrap();
    let ctx = ctx_with(temp.path());

    let write = tool("write");
    let result = write
        .execute(
            json!({ "path": "hello.txt", "content": "hello\nworld\n" }),
            &ctx,
        )
        .await
        .unwrap();
    assert!(result.contains("wrote"));
    assert!(result.contains("hello.txt"));

    let read = tool("read");
    let text = read
        .execute(json!({ "path": "hello.txt" }), &ctx)
        .await
        .unwrap();
    assert!(text.contains("hello"));
    assert!(text.contains("world"));
    assert!(text.contains('1'));

    let offset = read
        .execute(
            json!({ "path": "hello.txt", "offset": 2, "limit": 1 }),
            &ctx,
        )
        .await
        .unwrap();
    assert!(offset.contains("world"));
    assert!(!offset.contains("hello"));

    let edit = tool("edit");
    let result = edit
        .execute(
            json!({ "path": "hello.txt", "old_string": "world", "new_string": "there" }),
            &ctx,
        )
        .await
        .unwrap();
    assert!(result.contains("replaced 1"));

    let text = read
        .execute(json!({ "path": "hello.txt" }), &ctx)
        .await
        .unwrap();
    assert!(text.contains("there"));
    assert!(!text.contains("world"));

    std::fs::write(temp.path().join("dup.txt"), "a a a").unwrap();
    let error = edit
        .execute(
            json!({ "path": "dup.txt", "old_string": "a", "new_string": "b" }),
            &ctx,
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("matched 3 times"));

    let result = edit
        .execute(
            json!({
                "path": "dup.txt",
                "old_string": "a",
                "new_string": "b",
                "replace_all": true
            }),
            &ctx,
        )
        .await
        .unwrap();
    assert!(result.contains("replaced 3"));
    let contents = std::fs::read_to_string(temp.path().join("dup.txt")).unwrap();
    assert_eq!(contents, "b b b");
}

#[tokio::test]
async fn write_creates_parent_directories() {
    let temp = TempDir::new().unwrap();
    let ctx = ctx_with(temp.path());
    tool("write")
        .execute(
            json!({ "path": "deep/nested/file.txt", "content": "data" }),
            &ctx,
        )
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(temp.path().join("deep/nested/file.txt")).unwrap(),
        "data"
    );
}

#[tokio::test]
async fn change_budget_rejects_over_limit() {
    let temp = TempDir::new().unwrap();
    let mut ctx = ctx_with(temp.path());
    ctx.budget = Some(Arc::new(ChangeBudget::new(2)));
    let write = tool("write");

    write
        .execute(json!({ "path": "a.txt", "content": "1\n2\n" }), &ctx)
        .await
        .unwrap();

    let error = write
        .execute(
            json!({ "path": "b.txt", "content": "1\n2\n3\n4\n5\n" }),
            &ctx,
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("change budget exceeded"));

    let log = write
        .execute(
            json!({ "path": ".ren/large.jsonl", "content": "1\n2\n3\n4\n5\n6\n7\n8\n" }),
            &ctx,
        )
        .await;
    assert!(log.is_ok());
}

#[tokio::test]
async fn grep_finds_matches_and_ignores_git() {
    let temp = TempDir::new().unwrap();
    std::fs::create_dir_all(temp.path().join(".git")).unwrap();
    std::fs::write(temp.path().join(".git/secret.txt"), "needle in git\n").unwrap();
    std::fs::write(temp.path().join("a.txt"), "hello needle world\n").unwrap();
    std::fs::create_dir_all(temp.path().join("target")).unwrap();
    std::fs::write(temp.path().join("target/build.txt"), "needle in target\n").unwrap();

    let ctx = ctx_with(temp.path());
    let output = tool("grep")
        .execute(json!({ "pattern": "needle" }), &ctx)
        .await
        .unwrap();

    assert!(output.contains("a.txt"));
    assert!(!output.contains(".git"));
    assert!(!output.contains("target/"));

    let filtered = tool("grep")
        .execute(json!({ "pattern": "needle", "glob": "*.txt" }), &ctx)
        .await
        .unwrap();
    assert!(filtered.contains("a.txt"));
}

#[tokio::test]
async fn glob_and_ls_work() {
    let temp = TempDir::new().unwrap();
    std::fs::create_dir_all(temp.path().join("src")).unwrap();
    std::fs::write(temp.path().join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(temp.path().join("src/lib.rs"), "pub fn x() {}\n").unwrap();
    std::fs::write(temp.path().join("README.md"), "# readme\n").unwrap();

    let ctx = ctx_with(temp.path());
    let globbed = tool("glob")
        .execute(json!({ "pattern": "**/*.rs" }), &ctx)
        .await
        .unwrap();
    assert!(globbed.contains("src/main.rs"));
    assert!(globbed.contains("src/lib.rs"));
    assert!(!globbed.contains("README.md"));

    let listed = tool("ls").execute(json!({}), &ctx).await.unwrap();
    assert!(listed.contains("src/"));
    assert!(listed.contains("README.md"));
}

#[tokio::test]
async fn bash_runs_commands_and_enforces_allowlist() {
    let temp = TempDir::new().unwrap();
    let ctx = ctx_with(temp.path());

    let bash = BashTool::new(Vec::new());
    let output = bash
        .execute(json!({ "command": "printf hello" }), &ctx)
        .await
        .unwrap();
    assert!(output.contains("hello"));
    assert!(output.contains("exit code: 0"));

    let failing = bash
        .execute(json!({ "command": "printf bad; exit 3" }), &ctx)
        .await
        .unwrap();
    assert!(failing.contains("bad"));
    assert!(failing.contains("exit code: 3"));

    let denied = BashTool::new(vec!["echo".to_string()]);
    let error = denied
        .execute(json!({ "command": "printf hello" }), &ctx)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("not allowed"));

    let allowed = BashTool::new(vec!["printf".to_string()]);
    let output = allowed
        .execute(json!({ "command": "printf ok" }), &ctx)
        .await
        .unwrap();
    assert!(output.contains("ok"));
}

#[tokio::test]
async fn bash_respects_timeout() {
    let temp = TempDir::new().unwrap();
    let mut ctx = ctx_with(temp.path());
    ctx.bash_timeout_s = 1;
    let bash = BashTool::new(Vec::new());

    let start = std::time::Instant::now();
    let error = bash
        .execute(json!({ "command": "sleep 2" }), &ctx)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("timed out"));
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
}

#[tokio::test]
async fn mcp_mock_server_lists_and_calls_tools() {
    let temp = TempDir::new().unwrap();
    let script = temp.path().join("mock_mcp.sh");
    std::fs::write(
        &script,
        r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2024-11-05","capabilities":{},"serverInfo":{"name":"mock","version":"0.1"}}}\n' "$id"
      ;;
    *'"method":"notifications/initialized"'*)
      ;;
    *'"method":"tools/list"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"echo","description":"Echo text","inputSchema":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}}]}}\n' "$id"
      ;;
    *'"method":"tools/call"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"hello from mock"}],"isError":false}}\n' "$id"
      ;;
  esac
done
"#,
    )
    .unwrap();

    let manifest = ToolsManifest {
        servers: vec![McpServerConfig {
            name: "mock".to_string(),
            command: "sh".to_string(),
            args: vec![script.to_string_lossy().into_owned()],
            ..Default::default()
        }],
        ..Default::default()
    };

    let (manager, tools) = connect_all(&manifest).await.unwrap();
    assert_eq!(manager.server_count(), 1);
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name(), "echo");
    assert_eq!(tools[0].description(), "Echo text");
    assert!(!tools[0].parallel_safe());

    let ctx = ToolContext::new(temp.path().to_path_buf());
    let output = tools[0]
        .execute(json!({ "text": "hi" }), &ctx)
        .await
        .unwrap();
    assert!(output.contains("hello from mock"));
}
