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
    pub summary: Option<String>,
}

#[derive(Debug)]
struct MemoryCandidate {
    id: String,
    text: String,
    importance: i64,
    use_count: i64,
    updated_ms: i64,
    created_ms: i64,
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
                updated_ms INTEGER NOT NULL DEFAULT 0,
                scope TEXT NOT NULL DEFAULT 'project',
                kind TEXT NOT NULL DEFAULT 'note',
                importance INTEGER NOT NULL DEFAULT 3,
                use_count INTEGER NOT NULL DEFAULT 0,
                last_used_ms INTEGER,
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
                answer TEXT,
                summary TEXT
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
        ensure_column(&conn, "memory", "updated_ms", "INTEGER NOT NULL DEFAULT 0")?;
        ensure_column(&conn, "memory", "kind", "TEXT NOT NULL DEFAULT 'note'")?;
        ensure_column(&conn, "memory", "importance", "INTEGER NOT NULL DEFAULT 3")?;
        ensure_column(&conn, "memory", "use_count", "INTEGER NOT NULL DEFAULT 0")?;
        ensure_column(&conn, "memory", "last_used_ms", "INTEGER")?;
        ensure_column(&conn, "sessions", "summary", "TEXT")?;
        Ok(())
    }

    pub fn remember(
        &self,
        text: &str,
        tags: &str,
        kind: &str,
        importance: i64,
        source_session: Option<&str>,
    ) -> Result<(), String> {
        let conn = self.connect()?;
        let id = format!("mem_{}", now_millis());
        let now = now_millis();
        conn.execute(
            "INSERT INTO memory(id, created_ms, updated_ms, scope, kind, importance, tags, text, source_session) VALUES (?1, ?2, ?2, 'project', ?3, ?4, ?5, ?6, ?7)",
            params![id, now, kind, importance.clamp(1, 5), tags, text, source_session],
        )
        .map_err(|e| format!("failed to insert memory: {e}"))?;
        Ok(())
    }

    pub fn list_memory(&self, limit: usize) -> Result<Vec<String>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare("SELECT text FROM memory ORDER BY importance DESC, updated_ms DESC, created_ms DESC LIMIT ?1")
            .map_err(|e| format!("failed to query memory: {e}"))?;
        let rows = stmt
            .query_map(params![limit as i64], |row| row.get::<_, String>(0))
            .map_err(|e| format!("failed to read memory rows: {e}"))?;
        collect_rows(rows)
    }

    pub fn recall_memory(&self, query: &str, limit: usize) -> Result<Vec<String>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, text, importance, use_count, updated_ms, created_ms FROM memory LIMIT 1000",
            )
            .map_err(|e| format!("failed to query memory candidates: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(MemoryCandidate {
                    id: row.get(0)?,
                    text: row.get(1)?,
                    importance: row.get(2)?,
                    use_count: row.get(3)?,
                    updated_ms: row.get(4)?,
                    created_ms: row.get(5)?,
                })
            })
            .map_err(|e| format!("failed to read memory candidates: {e}"))?;
        let entries = collect_rows(rows)?;
        let query_terms = terms(query);
        let mut scored = entries
            .into_iter()
            .map(|entry| {
                let text_terms = terms(&entry.text);
                let lexical = query_terms
                    .iter()
                    .filter(|term| text_terms.contains(*term))
                    .count() as i64;
                let recency = entry.updated_ms.max(entry.created_ms) / 3_600_000;
                let score = lexical * 10_000
                    + entry.importance * 1_000
                    + entry.use_count * 100
                    + recency.rem_euclid(100);
                (lexical, score, entry)
            })
            .filter(|(lexical, _, _)| *lexical > 0 || query_terms.is_empty())
            .collect::<Vec<_>>();
        scored.sort_by(|a, b| b.1.cmp(&a.1));
        let selected = scored
            .into_iter()
            .take(limit)
            .map(|(_, _, entry)| entry)
            .collect::<Vec<_>>();
        self.mark_memory_used(&selected)?;
        Ok(selected.into_iter().map(|entry| entry.text).collect())
    }

    fn mark_memory_used(&self, recalled: &[MemoryCandidate]) -> Result<(), String> {
        if recalled.is_empty() {
            return Ok(());
        }
        let mut conn = self.connect()?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("failed to start memory usage tx: {e}"))?;
        let now = now_millis();
        for entry in recalled {
            tx.execute(
                "UPDATE memory SET use_count = use_count + 1, last_used_ms = ?1, updated_ms = ?1 WHERE id = ?2",
                params![now, entry.id],
            )
            .map_err(|e| format!("failed to update memory usage: {e}"))?;
        }
        tx.commit()
            .map_err(|e| format!("failed to commit memory usage: {e}"))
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

    pub fn prune_memory(&self, keep: usize) -> Result<usize, String> {
        let conn = self.connect()?;
        conn.execute(
            r#"
            DELETE FROM memory
            WHERE id NOT IN (
                SELECT id FROM memory
                ORDER BY importance DESC, use_count DESC, updated_ms DESC, created_ms DESC
                LIMIT ?1
            )
            "#,
            params![keep as i64],
        )
        .map_err(|e| format!("failed to prune memory: {e}"))
    }

    pub fn save_session(
        &self,
        session_id: &str,
        workdir: &Path,
        task: &str,
        model: &str,
        outcome: &str,
        answer: Option<&str>,
        summary: Option<&str>,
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
            INSERT INTO sessions(id, created_ms, updated_ms, workdir, task, model, outcome, answer, summary)
            VALUES (?1, ?2, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ON CONFLICT(id) DO UPDATE SET
                updated_ms=excluded.updated_ms,
                workdir=excluded.workdir,
                task=excluded.task,
                model=excluded.model,
                outcome=excluded.outcome,
                answer=excluded.answer,
                summary=excluded.summary
            "#,
            params![
                session_id,
                now,
                workdir.display().to_string(),
                task,
                model,
                outcome,
                answer,
                summary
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

    pub fn load_resume_messages(
        &self,
        session_id: &str,
        tail: usize,
    ) -> Result<Vec<Message>, String> {
        let all = self.load_messages(session_id)?;
        if all.len() <= tail + 1 {
            return Ok(all);
        }
        let summary = self.session_summary(session_id)?;
        let mut out = Vec::new();
        if let Some(system) = all.iter().find(|m| m.role == "system").cloned() {
            out.push(system);
        }
        if let Some(summary) = summary {
            out.push(Message::system(format!(
                "[RESUMED SESSION SUMMARY - REFERENCE ONLY]\n{summary}"
            )));
        }
        let start = all.len().saturating_sub(tail);
        out.extend(all[start..].iter().cloned());
        Ok(out)
    }

    pub fn session_summary(&self, session_id: &str) -> Result<Option<String>, String> {
        let conn = self.connect()?;
        conn.query_row(
            "SELECT summary FROM sessions WHERE id = ?1",
            params![session_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map(|v| v.flatten())
        .map_err(|e| format!("failed to load session summary: {e}"))
    }

    pub fn list_sessions(&self, limit: usize) -> Result<Vec<SessionRow>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, updated_ms, task, model, outcome, summary FROM sessions ORDER BY updated_ms DESC LIMIT ?1",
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
                    summary: row.get(5)?,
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
                SELECT DISTINCT s.id, s.updated_ms, s.outcome, s.task, s.summary
                FROM sessions s
                LEFT JOIN messages m ON m.session_id = s.id
                WHERE s.task LIKE ?1 OR s.answer LIKE ?1 OR s.summary LIKE ?1 OR m.content LIKE ?1
                ORDER BY s.updated_ms DESC
                LIMIT ?2
                "#,
            )
            .map_err(|e| format!("failed to prepare session search: {e}"))?;
        let rows = stmt
            .query_map(params![pattern, limit as i64], |row| {
                Ok(format!(
                    "{} [{}] {} - {}{}",
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?
                        .map(|s| format!(" | {s}"))
                        .unwrap_or_default()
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

    pub fn delete_session(&self, session_id: &str) -> Result<bool, String> {
        let mut conn = self.connect()?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("failed to start delete session tx: {e}"))?;
        tx.execute(
            "DELETE FROM messages WHERE session_id = ?1",
            params![session_id],
        )
        .map_err(|e| format!("failed to delete session messages: {e}"))?;
        tx.execute(
            "DELETE FROM tool_events WHERE session_id = ?1",
            params![session_id],
        )
        .map_err(|e| format!("failed to delete session tool events: {e}"))?;
        let deleted = tx
            .execute("DELETE FROM sessions WHERE id = ?1", params![session_id])
            .map_err(|e| format!("failed to delete session row: {e}"))?;
        tx.commit()
            .map_err(|e| format!("failed to commit delete session: {e}"))?;
        Ok(deleted > 0)
    }
}

fn collect_rows<T>(
    rows: rusqlite::MappedRows<'_, impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>>,
) -> Result<Vec<T>, String> {
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| format!("failed to collect sqlite rows: {e}"))
}

fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<(), String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| format!("failed to inspect table {table}: {e}"))?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| format!("failed to read columns for {table}: {e}"))?;
    let columns = collect_rows(rows)?;
    if columns.iter().any(|name| name == column) {
        return Ok(());
    }
    conn.execute(
        &format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"),
        [],
    )
    .map_err(|e| format!("failed to add column {table}.{column}: {e}"))?;
    Ok(())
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
        db.remember("Prefer uv run for Python", "python", "rule", 5, Some("s1"))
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
            Some("summary hello"),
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
        assert_eq!(
            db.session_summary("s1").unwrap().as_deref(),
            Some("summary hello")
        );
        assert!(db.delete_session("s1").unwrap());
        assert!(!db.has_session("s1").unwrap());
        assert!(db.load_messages("s1").unwrap().is_empty());
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn prunes_low_priority_memory() {
        let dir = temp_dir();
        let db = ShadowDb::open(&dir).unwrap();
        db.remember("low value", "", "note", 1, None).unwrap();
        db.remember("critical rule", "", "rule", 5, None).unwrap();
        assert_eq!(db.prune_memory(1).unwrap(), 1);
        let items = db.list_memory(10).unwrap();
        assert_eq!(items, vec!["critical rule"]);
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn recall_prefers_importance_when_lexical_ties() {
        let dir = temp_dir();
        let db = ShadowDb::open(&dir).unwrap();
        db.remember("deploy target maybe wasm", "deploy", "note", 1, None)
            .unwrap();
        db.remember(
            "deploy target riscv64 static musl",
            "deploy",
            "rule",
            5,
            None,
        )
        .unwrap();
        let recalled = db.recall_memory("deploy target", 1).unwrap();
        assert_eq!(recalled, vec!["deploy target riscv64 static musl"]);
        fs::remove_dir_all(dir).ok();
    }
}
