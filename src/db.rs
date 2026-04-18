use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use crate::{llm::Message, report::RunStats};

pub const DB_REL_PATH: &str = ".shadow/shadow.db";

#[derive(Debug, Clone)]
pub struct ShadowDb {
    path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct SessionRow {
    pub id: String,
    pub updated_ms: i64,
    pub task: String,
    pub model: String,
    pub outcome: String,
}

impl ShadowDb {
    pub fn open(base_dir: &Path) -> Result<Self, String> {
        let path = base_dir.join(DB_REL_PATH);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("failed to create db dir: {e}"))?;
        }
        let db = Self { path };
        db.init()?;
        Ok(db)
    }

    fn connect(&self) -> Result<Connection, String> {
        Connection::open(&self.path)
            .map_err(|e| format!("failed to open sqlite db {}: {e}", self.path.display()))
    }

    fn init(&self) -> Result<(), String> {
        let conn = self.connect()?;
        conn.execute_batch(
            r#"
            PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;

            CREATE TABLE IF NOT EXISTS memory (
                id TEXT PRIMARY KEY,
                created_ms INTEGER NOT NULL,
                scope TEXT NOT NULL DEFAULT 'project',
                tags TEXT NOT NULL DEFAULT '',
                text TEXT NOT NULL,
                source_session TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_memory_created ON memory(created_ms DESC);

            CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY,
                created_ms INTEGER NOT NULL,
                updated_ms INTEGER NOT NULL,
                workdir TEXT NOT NULL,
                task TEXT NOT NULL,
                model TEXT NOT NULL,
                outcome TEXT NOT NULL,
                answer TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_sessions_updated ON sessions(updated_ms DESC);

            CREATE TABLE IF NOT EXISTS messages (
                session_id TEXT NOT NULL,
                ord INTEGER NOT NULL,
                role TEXT NOT NULL,
                content TEXT,
                tool_call_id TEXT,
                tool_calls_json TEXT,
                PRIMARY KEY(session_id, ord)
            );

            CREATE TABLE IF NOT EXISTS tool_events (
                session_id TEXT NOT NULL,
                ord INTEGER NOT NULL,
                turn INTEGER,
                name TEXT,
                arguments_json TEXT,
                succeeded INTEGER,
                duration_s REAL,
                result_length INTEGER,
                error TEXT,
                PRIMARY KEY(session_id, ord)
            );
            "#,
        )
        .map_err(|e| format!("failed to init sqlite schema: {e}"))?;
        Ok(())
    }

    pub fn remember(
        &self,
        text: &str,
        tags: &str,
        source_session: Option<&str>,
    ) -> Result<(), String> {
        let conn = self.connect()?;
        let id = format!("mem_{}", now_millis());
        conn.execute(
            "INSERT INTO memory(id, created_ms, scope, tags, text, source_session) VALUES (?1, ?2, 'project', ?3, ?4, ?5)",
            params![id, now_millis(), tags, text, source_session],
        )
        .map_err(|e| format!("failed to insert memory: {e}"))?;
        Ok(())
    }

    pub fn list_memory(&self, limit: usize) -> Result<Vec<String>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare("SELECT text FROM memory ORDER BY created_ms DESC LIMIT ?1")
            .map_err(|e| format!("failed to query memory: {e}"))?;
        let rows = stmt
            .query_map(params![limit as i64], |row| row.get::<_, String>(0))
            .map_err(|e| format!("failed to read memory rows: {e}"))?;
        collect_rows(rows)
    }

    pub fn recall_memory(&self, query: &str, limit: usize) -> Result<Vec<String>, String> {
        let entries = self.list_memory(1000)?;
        let query_terms = terms(query);
        let mut scored = entries
            .into_iter()
            .map(|text| {
                let text_terms = terms(&text);
                let score = query_terms
                    .iter()
                    .filter(|term| text_terms.contains(*term))
                    .count();
                (score, text)
            })
            .filter(|(score, _)| *score > 0 || query_terms.is_empty())
            .collect::<Vec<_>>();
        scored.sort_by(|a, b| b.0.cmp(&a.0));
        Ok(scored
            .into_iter()
            .take(limit)
            .map(|(_, text)| text)
            .collect())
    }

    pub fn forget_memory(&self, needle: &str) -> Result<usize, String> {
        let conn = self.connect()?;
        let pattern = format!("%{needle}%");
        conn.execute(
            "DELETE FROM memory WHERE id = ?1 OR text LIKE ?2",
            params![needle, pattern],
        )
        .map_err(|e| format!("failed to forget memory: {e}"))
    }

    pub fn save_session(
        &self,
        session_id: &str,
        workdir: &Path,
        task: &str,
        model: &str,
        outcome: &str,
        answer: Option<&str>,
        messages: &[Message],
        stats: &RunStats,
    ) -> Result<(), String> {
        let mut conn = self.connect()?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("failed to start sqlite tx: {e}"))?;
        let now = now_millis();
        tx.execute(
            r#"
            INSERT INTO sessions(id, created_ms, updated_ms, workdir, task, model, outcome, answer)
            VALUES (?1, ?2, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(id) DO UPDATE SET
                updated_ms=excluded.updated_ms,
                workdir=excluded.workdir,
                task=excluded.task,
                model=excluded.model,
                outcome=excluded.outcome,
                answer=excluded.answer
            "#,
            params![
                session_id,
                now,
                workdir.display().to_string(),
                task,
                model,
                outcome,
                answer
            ],
        )
        .map_err(|e| format!("failed to upsert session: {e}"))?;
        tx.execute(
            "DELETE FROM messages WHERE session_id = ?1",
            params![session_id],
        )
        .map_err(|e| format!("failed to clear old messages: {e}"))?;
        for (idx, message) in messages.iter().enumerate() {
            let tool_calls_json = message
                .tool_calls
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(|e| format!("failed to encode tool calls: {e}"))?;
            tx.execute(
                "INSERT INTO messages(session_id, ord, role, content, tool_call_id, tool_calls_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    session_id,
                    idx as i64,
                    message.role,
                    message.content,
                    message.tool_call_id,
                    tool_calls_json
                ],
            )
            .map_err(|e| format!("failed to insert message: {e}"))?;
        }

        tx.execute(
            "DELETE FROM tool_events WHERE session_id = ?1",
            params![session_id],
        )
        .map_err(|e| format!("failed to clear old tool events: {e}"))?;
        for (idx, event) in stats.timeline.iter().enumerate() {
            tx.execute(
                "INSERT INTO tool_events(session_id, ord, turn, name, arguments_json, succeeded, duration_s, result_length, error) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    session_id,
                    idx as i64,
                    event.get("turn").and_then(Value::as_i64),
                    event.get("name").and_then(Value::as_str),
                    event.get("arguments").map(Value::to_string),
                    event.get("succeeded").and_then(Value::as_bool).map(i64::from),
                    event.get("duration_s").and_then(Value::as_f64),
                    event.get("result_length").and_then(Value::as_i64),
                    event.get("error").and_then(Value::as_str),
                ],
            )
            .map_err(|e| format!("failed to insert tool event: {e}"))?;
        }
        tx.commit()
            .map_err(|e| format!("failed to commit session: {e}"))?;
        Ok(())
    }

    pub fn load_messages(&self, session_id: &str) -> Result<Vec<Message>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT role, content, tool_call_id, tool_calls_json FROM messages WHERE session_id = ?1 ORDER BY ord ASC",
            )
            .map_err(|e| format!("failed to prepare messages query: {e}"))?;
        let rows = stmt
            .query_map(params![session_id], |row| {
                let tool_calls_json: Option<String> = row.get(3)?;
                let tool_calls = match tool_calls_json {
                    Some(raw) => serde_json::from_str(&raw).ok(),
                    None => None,
                };
                Ok(Message {
                    role: row.get(0)?,
                    content: row.get(1)?,
                    tool_call_id: row.get(2)?,
                    tool_calls,
                })
            })
            .map_err(|e| format!("failed to read messages: {e}"))?;
        collect_rows(rows)
    }

    pub fn list_sessions(&self, limit: usize) -> Result<Vec<SessionRow>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, updated_ms, task, model, outcome FROM sessions ORDER BY updated_ms DESC LIMIT ?1",
            )
            .map_err(|e| format!("failed to prepare sessions query: {e}"))?;
        let rows = stmt
            .query_map(params![limit as i64], |row| {
                Ok(SessionRow {
                    id: row.get(0)?,
                    updated_ms: row.get(1)?,
                    task: row.get(2)?,
                    model: row.get(3)?,
                    outcome: row.get(4)?,
                })
            })
            .map_err(|e| format!("failed to read sessions: {e}"))?;
        collect_rows(rows)
    }

    pub fn search_sessions(&self, query: &str, limit: usize) -> Result<Vec<String>, String> {
        let pattern = format!("%{query}%");
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                r#"
                SELECT DISTINCT s.id, s.updated_ms, s.outcome, s.task
                FROM sessions s
                LEFT JOIN messages m ON m.session_id = s.id
                WHERE s.task LIKE ?1 OR s.answer LIKE ?1 OR m.content LIKE ?1
                ORDER BY s.updated_ms DESC
                LIMIT ?2
                "#,
            )
            .map_err(|e| format!("failed to prepare session search: {e}"))?;
        let rows = stmt
            .query_map(params![pattern, limit as i64], |row| {
                Ok(format!(
                    "{} [{}] {} - {}",
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(3)?
                ))
            })
            .map_err(|e| format!("failed to search sessions: {e}"))?;
        collect_rows(rows)
    }

    pub fn has_session(&self, session_id: &str) -> Result<bool, String> {
        let conn = self.connect()?;
        conn.query_row(
            "SELECT 1 FROM sessions WHERE id = ?1 LIMIT 1",
            params![session_id],
            |_| Ok(()),
        )
        .optional()
        .map(|v| v.is_some())
        .map_err(|e| format!("failed to check session: {e}"))
    }
}

fn collect_rows<T>(
    rows: rusqlite::MappedRows<'_, impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>>,
) -> Result<Vec<T>, String> {
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| format!("failed to collect sqlite rows: {e}"))
}

pub fn new_session_id() -> String {
    format!("s_{}", now_millis())
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn terms(text: &str) -> std::collections::HashSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.len() >= 3)
        .map(|s| s.to_ascii_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "shadow-db-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn stores_and_recalls_memory() {
        let dir = temp_dir();
        let db = ShadowDb::open(&dir).unwrap();
        db.remember("Prefer uv run for Python", "python", Some("s1"))
            .unwrap();
        let recalled = db.recall_memory("python uv", 5).unwrap();
        assert_eq!(recalled, vec!["Prefer uv run for Python"]);
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn stores_and_loads_session_messages() {
        let dir = temp_dir();
        let db = ShadowDb::open(&dir).unwrap();
        let messages = vec![Message::system("sys"), Message::user("hello")];
        db.save_session(
            "s1",
            &dir,
            "task",
            "model",
            "success",
            Some("done"),
            &messages,
            &RunStats::default(),
        )
        .unwrap();
        assert!(db.has_session("s1").unwrap());
        assert_eq!(db.list_sessions(10).unwrap().len(), 1);
        let loaded = db.load_messages("s1").unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[1].content.as_deref(), Some("hello"));
        let found = db.search_sessions("hello", 10).unwrap();
        assert_eq!(found.len(), 1);
        fs::remove_dir_all(dir).ok();
    }
}
