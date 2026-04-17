use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::json;

use crate::llm::Message;

pub fn append(
    path: &Path,
    messages: &[Message],
    model: &str,
    completed: bool,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("failed to create trajectory dir: {e}"))?;
    }
    let conversations: Vec<_> = messages
        .iter()
        .filter_map(|m| {
            let from = match m.role.as_str() {
                "system" => "system",
                "user" => "human",
                "assistant" => "gpt",
                "tool" => "tool",
                _ => return None,
            };
            let value = m.content.clone().unwrap_or_else(|| {
                m.tool_calls
                    .as_ref()
                    .map(|calls| serde_json::to_string(calls).unwrap_or_default())
                    .unwrap_or_default()
            });
            Some(json!({"from": from, "value": value}))
        })
        .collect();
    let entry = json!({
        "conversations": conversations,
        "timestamp_ms": now_millis(),
        "model": model,
        "completed": completed,
    });
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("failed to open trajectory file: {e}"))?;
    writeln!(file, "{}", entry).map_err(|e| format!("failed to write trajectory: {e}"))
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}
