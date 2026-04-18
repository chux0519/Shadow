use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use serde_json::{Value, json};

use crate::config::{CommandsPolicy, Config, FilesPolicy};

#[derive(Debug, Default, Clone)]
pub struct RunStats {
    pub turns: usize,
    pub llm_calls: usize,
    pub tool_calls_total: usize,
    pub tool_calls_succeeded: usize,
    pub tool_calls_failed: usize,
    pub tool_calls_by_name: BTreeMap<String, ToolCounts>,
    pub compactions: usize,
    pub total_llm_time: Duration,
    pub total_tool_time: Duration,
    pub timeline: Vec<Value>,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct ToolCounts {
    pub succeeded: usize,
    pub failed: usize,
}

impl RunStats {
    pub fn record_tool(
        &mut self,
        turn: usize,
        name: &str,
        args: Option<Value>,
        result: &str,
        elapsed: Duration,
    ) {
        self.tool_calls_total += 1;
        self.total_tool_time += elapsed;
        let succeeded = !result.starts_with("error:");
        if succeeded {
            self.tool_calls_succeeded += 1;
        } else {
            self.tool_calls_failed += 1;
        }
        let counts = self.tool_calls_by_name.entry(name.to_string()).or_default();
        if succeeded {
            counts.succeeded += 1;
        } else {
            counts.failed += 1;
        }
        self.timeline.push(json!({
            "type": "tool_call",
            "turn": turn,
            "name": name,
            "arguments": args,
            "succeeded": succeeded,
            "duration_s": elapsed.as_secs_f64(),
            "result_length": result.len(),
            "error": if succeeded { Value::Null } else { Value::String(result.chars().take(500).collect()) },
        }));
    }
}

pub fn write_report(
    path: &Path,
    config: &Config,
    stats: &RunStats,
    outcome: &str,
    answer: Option<&str>,
    error_message: Option<&str>,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("failed to create report dir: {e}"))?;
    }
    let report = json!({
        "version": 1,
        "mode": "oneshot",
        "timestamp_ms": now_millis(),
        "session_id": config.session_id,
        "task": config.task,
        "model": config.model,
        "provider": "openai-compatible",
        "base_url": config.base_url,
        "settings": {
            "max_turns": config.max_iters,
            "context_chars": config.context_chars,
            "files": files_policy_name(config.files_policy),
            "commands": commands_policy_value(&config.commands_policy),
            "read_guard": config.read_guard,
        },
        "sandbox": {"mode": "builtin"},
        "result": {
            "outcome": outcome,
            "answer": answer,
            "exit_code": if outcome == "success" { 0 } else if outcome == "exhausted" { 2 } else { 1 },
            "error_message": error_message,
        },
        "stats": {
            "turns": stats.turns,
            "llm_calls": stats.llm_calls,
            "total_llm_time_s": stats.total_llm_time.as_secs_f64(),
            "total_tool_time_s": stats.total_tool_time.as_secs_f64(),
            "tool_calls_total": stats.tool_calls_total,
            "tool_calls_succeeded": stats.tool_calls_succeeded,
            "tool_calls_failed": stats.tool_calls_failed,
            "tool_calls_by_name": stats.tool_calls_by_name,
            "compactions": stats.compactions,
        },
        "timeline": stats.timeline,
    });
    fs::write(
        path,
        serde_json::to_string_pretty(&report)
            .map_err(|e| format!("failed to encode report: {e}"))?,
    )
    .map_err(|e| format!("failed to write report: {e}"))
}

fn files_policy_name(policy: FilesPolicy) -> &'static str {
    match policy {
        FilesPolicy::Some => "some",
        FilesPolicy::All => "all",
        FilesPolicy::None => "none",
    }
}

fn commands_policy_value(policy: &CommandsPolicy) -> Value {
    match policy {
        CommandsPolicy::All => Value::String("all".into()),
        CommandsPolicy::None => Value::String("none".into()),
        CommandsPolicy::Whitelist(items) => json!(items),
    }
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}
