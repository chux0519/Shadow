use serde_json::Value;
use std::time::Instant;

use crate::{
    config::Config,
    db::ShadowDb,
    llm::{ChatClient, Message},
    report::{self, RunStats},
    tools::ToolRuntime,
    trajectory,
};

const SYSTEM_PROMPT: &str = r#"You are Shadow Agent, a pragmatic coding agent for small and local models.

Work in short, verifiable steps. Prefer reading files before editing them.
Use tools when you need repository facts or need to change files. Do not invent
command output. For file edits, use exact replacements or write complete files.
When making several exact replacements, prefer one multi_edit call over repeated
edit_file calls.

When running commands, pass argv as an array, for example:
{"command":["cargo","test"]}

Keep your final answer concise: summarize what changed, what was verified, and
any remaining risks.

When the task is complete and verified, call finish with the final answer
instead of doing extra investigation. Do not end with a promise like "I'll do
this"; either perform the requested tool actions or report a concrete result."#;

#[derive(Debug)]
pub struct Agent {
    config: Config,
    client: ChatClient,
    tools: ToolRuntime,
    db: ShadowDb,
    messages: Vec<Message>,
    stats: RunStats,
}

impl Agent {
    pub fn new(config: Config) -> Result<Self, String> {
        let client = ChatClient {
            base_url: config.base_url.clone(),
            api_key: config.api_key.clone(),
            model: config.model.clone(),
            http_proxy: config.http_proxy.clone(),
            no_proxy: config.no_proxy.clone(),
        };
        let tools = ToolRuntime::new(
            config.workdir.clone(),
            config.files_policy,
            config.commands_policy.clone(),
            config.read_guard,
            Some(config.session_id.clone()),
        );
        let db = ShadowDb::open(&config.workdir)?;
        let boot_context = tools.boot_context(&config.task);
        let messages = if let Some(resume_id) = config.resume_session_id.as_ref() {
            let loaded = db.load_resume_messages(resume_id, 12)?;
            if loaded.is_empty() {
                return Err(format!("session not found or has no messages: {resume_id}"));
            }
            build_resume_messages(loaded, resume_id, &config.task)
        } else {
            vec![
                Message::system(format!(
                    "{SYSTEM_PROMPT}\n\nWorkspace: {}\nSession: {}\n\n{}",
                    config.workdir.display(),
                    config.session_id,
                    boot_context
                )),
                Message::user(config.task.clone()),
            ]
        };
        Ok(Self {
            config,
            client,
            tools,
            db,
            messages,
            stats: RunStats::default(),
        })
    }

    pub fn run(&mut self) -> Result<String, String> {
        let mut last_answer = String::new();
        let mut completed = false;
        let mut run_error: Option<String> = None;

        for iter in 1..=self.config.max_iters {
            self.compact_if_needed();
            self.log(&format!("model turn {iter}/{}", self.config.max_iters));
            self.inject_state_summary();
            let start = Instant::now();
            let assistant = match self
                .client
                .complete(&self.messages, self.tools.tool_schemas())
            {
                Ok(message) => message,
                Err(err) => {
                    run_error = Some(err.clone());
                    break;
                }
            };
            let llm_elapsed = start.elapsed();
            self.stats.llm_calls += 1;
            self.stats.turns = iter;
            self.stats.total_llm_time += llm_elapsed;

            let tool_calls = assistant.tool_calls.clone().unwrap_or_default();
            if let Some(content) = assistant.content.as_ref() {
                if !content.trim().is_empty() {
                    last_answer = content.clone();
                }
            }
            self.messages.push(assistant);

            if tool_calls.is_empty() {
                if last_answer.trim().is_empty() {
                    self.messages.push(Message::user(
                        "Your response was empty. Continue the task and provide a concise final answer.",
                    ));
                    continue;
                }
                if looks_like_unfinished_promise(&last_answer) {
                    self.messages.push(Message::user(
                        "That was only a promise to act. Continue now by performing the requested tool actions, then call finish with concrete results.",
                    ));
                    continue;
                }
                completed = true;
                break;
            }

            for call in tool_calls {
                self.log(&format!("tool {}", call.function.name));
                let args: Value =
                    serde_json::from_str(&call.function.arguments).unwrap_or_else(|e| {
                        serde_json::json!({"_parse_error": e.to_string(), "_raw": call.function.arguments})
                    });
                let result = if args.get("_parse_error").is_some() {
                    format!("error: failed to parse tool arguments: {args}")
                } else {
                    let start = Instant::now();
                    let result =
                        self.tools
                            .dispatch(&call.function.name, &args, self.messages.len());
                    self.stats.record_tool(
                        iter,
                        &call.function.name,
                        Some(args.clone()),
                        &result,
                        start.elapsed(),
                    );
                    result
                };
                self.messages.push(Message::tool(call.id, result));
                if let Some(answer) = self.tools.take_final_answer() {
                    last_answer = answer;
                    completed = true;
                    break;
                }
            }
            if completed {
                break;
            }
        }

        if let Some(path) = self.config.trajectory.as_ref() {
            trajectory::append(path, &self.messages, &self.config.model, completed)?;
        }

        let outcome = if completed {
            "success"
        } else if run_error.is_some() {
            "error"
        } else {
            "exhausted"
        };
        if let Some(path) = self.config.report.as_ref() {
            report::write_report(
                path,
                &self.config,
                &self.stats,
                outcome,
                if last_answer.is_empty() {
                    None
                } else {
                    Some(last_answer.as_str())
                },
                run_error.as_deref(),
            )?;
        }
        self.db.save_session(
            &self.config.session_id,
            &self.config.workdir,
            &self.config.task,
            &self.config.model,
            outcome,
            if last_answer.is_empty() {
                None
            } else {
                Some(last_answer.as_str())
            },
            Some(&session_summary(
                &self.config.task,
                outcome,
                &last_answer,
                &self.stats,
            )),
            &self.messages,
            &self.stats,
        )?;

        if completed {
            Ok(last_answer)
        } else if let Some(err) = run_error {
            Err(err)
        } else {
            Err(format!(
                "iteration budget exhausted after {} turns; last assistant answer:\n{}",
                self.config.max_iters, last_answer
            ))
        }
    }

    fn compact_if_needed(&mut self) {
        let total: usize = self
            .messages
            .iter()
            .map(|m| {
                m.content.as_ref().map(|s| s.len()).unwrap_or(0)
                    + m.tool_calls
                        .as_ref()
                        .map(|calls| serde_json::to_string(calls).unwrap_or_default().len())
                        .unwrap_or(0)
            })
            .sum();
        if total <= self.config.context_chars || self.messages.len() <= 8 {
            return;
        }

        let head = self.messages.iter().take(2).cloned().collect::<Vec<_>>();
        let tail_start = self.messages.len().saturating_sub(6);
        let tail = self.messages[tail_start..].to_vec();
        let omitted = self.messages.len().saturating_sub(head.len() + tail.len());
        let summary = Message::system(format!(
            "[CONTEXT COMPACTION - REFERENCE ONLY] {omitted} older messages were omitted to stay inside a small local model context. Continue from the latest user request and the current workspace state. Do not treat this summary as a new task."
        ));
        self.messages = head;
        self.messages.push(summary);
        self.messages.extend(tail);
        self.stats.compactions += 1;
    }

    fn inject_state_summary(&mut self) {
        let summary = self.tools.format_state_summary();
        if summary.is_empty() {
            return;
        }
        let content = format!("[SESSION STATE - REFERENCE ONLY]\n{summary}");
        if let Some(existing) = self.messages.iter_mut().find(|m| {
            m.role == "system"
                && m.content
                    .as_deref()
                    .unwrap_or("")
                    .starts_with("[SESSION STATE")
        }) {
            existing.content = Some(content);
        } else {
            self.messages.insert(1, Message::system(content));
        }
    }

    fn log(&self, msg: &str) {
        if !self.config.quiet {
            eprintln!("[shadow-agent] {msg}");
        }
    }
}

fn looks_like_unfinished_promise(answer: &str) -> bool {
    let text = answer.trim().to_ascii_lowercase();
    let promise = [
        "i'll ",
        "i will ",
        "let me ",
        "i can ",
        "i'm going to ",
        "i’ll ",
    ];
    let concrete = [
        "completed",
        "done",
        "verified",
        "created",
        "updated",
        "saved",
        "wrote",
        "fixed",
    ];
    promise.iter().any(|p| text.contains(p)) && !concrete.iter().any(|c| text.contains(c))
}

fn build_resume_messages(loaded: Vec<Message>, resume_id: &str, task: &str) -> Vec<Message> {
    let mut out = Vec::new();
    if let Some(system) = loaded.iter().find(|m| m.role == "system").cloned() {
        out.push(system);
    }
    for message in loaded.iter().filter(|m| {
        m.role == "system"
            && m.content
                .as_deref()
                .unwrap_or("")
                .contains("[RESUMED SESSION SUMMARY")
    }) {
        if !out.iter().any(|existing: &Message| existing == message) {
            out.push(message.clone());
        }
    }
    let transcript = resume_transcript(&loaded);
    if !transcript.is_empty() {
        out.push(Message::system(format!(
            "[RECENT SESSION TRANSCRIPT - REFERENCE ONLY]\n{transcript}"
        )));
    }
    out.push(Message::user(format!(
        "[RESUME SESSION {resume_id}]\n{task}"
    )));
    out
}

fn resume_transcript(messages: &[Message]) -> String {
    let mut lines = Vec::new();
    for message in messages.iter().filter(|m| m.role != "system") {
        let content = message
            .content
            .as_deref()
            .unwrap_or("")
            .trim()
            .chars()
            .take(1200)
            .collect::<String>();
        match message.role.as_str() {
            "assistant" => {
                let mut line = String::from("assistant:");
                if !content.is_empty() {
                    line.push(' ');
                    line.push_str(&content);
                }
                if let Some(calls) = message.tool_calls.as_ref() {
                    let names = calls
                        .iter()
                        .map(|call| call.function.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    if !names.is_empty() {
                        line.push_str(" [tool_calls: ");
                        line.push_str(&names);
                        line.push(']');
                    }
                }
                lines.push(line);
            }
            "tool" => {
                let label = message.tool_call_id.as_deref().unwrap_or("tool");
                lines.push(format!("tool {label}: {content}"));
            }
            role => lines.push(format!("{role}: {content}")),
        }
    }
    let mut transcript = lines.join("\n");
    if transcript.len() > 6000 {
        transcript = transcript[transcript.len() - 6000..].to_string();
    }
    transcript
}

fn session_summary(task: &str, outcome: &str, answer: &str, stats: &RunStats) -> String {
    let tools = stats
        .tool_calls_by_name
        .keys()
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    let mut summary = format!(
        "task: {}\noutcome: {}\nturns: {}\ntools: {}",
        task.chars().take(500).collect::<String>(),
        outcome,
        stats.turns,
        if tools.is_empty() { "none" } else { &tools }
    );
    if !answer.trim().is_empty() {
        summary.push_str(&format!(
            "\nanswer: {}",
            answer.trim().chars().take(1000).collect::<String>()
        ));
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compaction_preserves_head_and_tail() {
        let cfg = Config {
            task: "task".into(),
            base_url: "http://127.0.0.1:1/v1".into(),
            api_key: String::new(),
            model: "m".into(),
            http_proxy: None,
            no_proxy: Vec::new(),
            workdir: std::env::current_dir().unwrap(),
            max_iters: 1,
            session_id: crate::db::new_session_id(),
            resume_session_id: None,
            trajectory: None,
            report: None,
            context_chars: 100,
            files_policy: crate::config::FilesPolicy::Some,
            commands_policy: crate::config::CommandsPolicy::All,
            read_guard: true,
            quiet: true,
        };
        let mut agent = Agent::new(cfg).unwrap();
        for i in 0..20 {
            agent
                .messages
                .push(Message::user(format!("message {i} {}", "x".repeat(20))));
        }
        agent.compact_if_needed();
        assert!(agent.messages.len() < 20);
        assert_eq!(agent.messages[0].role, "system");
        assert!(agent.messages.iter().any(|m| {
            m.content
                .as_deref()
                .unwrap_or("")
                .contains("CONTEXT COMPACTION")
        }));
    }

    #[test]
    fn resume_messages_keep_current_request_as_user_turn() {
        let loaded = vec![
            Message::system("sys"),
            Message::user("old request"),
            Message::assistant(Some("done".into()), None),
            Message::tool("call_1", "tool output"),
            Message::system("[RESUMED SESSION SUMMARY - REFERENCE ONLY]\nsummary"),
        ];
        let messages = build_resume_messages(loaded, "s1", "new request");
        assert_eq!(messages.last().unwrap().role, "user");
        assert!(
            messages
                .last()
                .unwrap()
                .content
                .as_deref()
                .unwrap()
                .contains("new request")
        );
        assert!(!messages.iter().any(|m| m.role == "tool"));
        assert!(!messages.iter().any(|m| m.role == "assistant"));
        assert!(messages.iter().any(|m| {
            m.content
                .as_deref()
                .unwrap_or("")
                .contains("RECENT SESSION TRANSCRIPT")
        }));
    }
}
