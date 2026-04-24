use std::{
    collections::VecDeque,
    fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
    time::Duration,
};

use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyModifiers},
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Position},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

use crate::{
    agent::{Agent, AgentEvent},
    cli::Args,
    config::Config,
    db::ShadowDb,
};

#[derive(Debug, Clone)]
struct LocalCliOpts {
    args: Args,
    session_id: String,
    new_session: bool,
    self_check: bool,
    once: Option<String>,
}

pub fn run(argv: Vec<String>) -> Result<(), String> {
    let opts = LocalCliOpts::parse(argv)?;
    let mut startup_args = opts.args.clone();
    startup_args.task = Some("Shadow CLI startup".to_string());
    let config = Config::load(startup_args)?;
    persist_operational_context(&config.workdir, &opts.session_id)?;
    if let Some(task) = opts.once.as_ref() {
        let answer = run_turn(&opts, task)?;
        if !answer.trim().is_empty() {
            println!("{answer}");
        }
        return Ok(());
    }

    run_tui(opts, config)
}

fn run_turn(opts: &LocalCliOpts, task: &str) -> Result<String, String> {
    let mut args = opts.args.clone();
    args.task = Some(task.to_string());
    args.session_id = Some(opts.session_id.clone());
    if !opts.new_session && session_exists(&args, &opts.session_id)? {
        args.resume = Some(opts.session_id.clone());
    } else {
        args.resume = None;
    }
    let config = Config::load(args)?;
    let mut agent = Agent::new(config)?;
    agent.run()
}

#[derive(Debug)]
enum TuiMsg {
    Event {
        run_id: u64,
        event: AgentEvent,
    },
    Done {
        run_id: u64,
        result: Result<String, String>,
    },
}

#[derive(Debug)]
struct TuiState {
    opts: LocalCliOpts,
    config: Config,
    input: String,
    lines: Vec<String>,
    queued_tasks: VecDeque<String>,
    running: bool,
    rx: Option<Receiver<TuiMsg>>,
    cancel_flag: Option<Arc<AtomicBool>>,
    run_id: u64,
    scroll: u16,
    status: String,
    history: Vec<String>,
    history_index: Option<usize>,
    draft_before_history: String,
    show_tool_details: bool,
    switch_to_queue_after_tool_end: bool,
}

impl TuiState {
    fn new(opts: LocalCliOpts, config: Config) -> Self {
        let status = format!(
            "model={} provider={} cwd={} session={} max_iters={}",
            config.model,
            config.provider,
            config.workdir.display(),
            opts.session_id,
            config.max_iters
        );
        let history = load_cli_history(&config.workdir);
        Self {
            opts,
            config,
            input: String::new(),
            lines: vec![
                "Shadow CLI. Enter submits, Ctrl+J inserts newline, /help shows commands."
                    .to_string(),
            ],
            queued_tasks: VecDeque::new(),
            running: false,
            rx: None,
            cancel_flag: None,
            run_id: 0,
            scroll: 0,
            status,
            history,
            history_index: None,
            draft_before_history: String::new(),
            show_tool_details: false,
            switch_to_queue_after_tool_end: false,
        }
    }

    fn push_line(&mut self, line: impl Into<String>) {
        self.lines.push(line.into());
        const MAX_LINES: usize = 2000;
        if self.lines.len() > MAX_LINES {
            let drop_count = self.lines.len() - MAX_LINES;
            self.lines.drain(0..drop_count);
        }
    }

    fn refresh_status(&mut self) {
        self.status = format!(
            "model={} provider={} cwd={} session={} max_iters={} {} queued={}",
            self.config.model,
            self.config.provider,
            self.config.workdir.display(),
            self.opts.session_id,
            self.config.max_iters,
            if self.running { "running" } else { "ready" },
            self.queued_tasks.len()
        );
    }

    fn reload_config(&mut self) {
        let mut args = self.opts.args.clone();
        args.task = Some("Shadow CLI metadata".to_string());
        args.session_id = Some(self.opts.session_id.clone());
        if let Ok(config) = Config::load(args) {
            self.config = config;
        }
        self.refresh_status();
    }

    fn start_turn(&mut self, task: String) {
        if self.running {
            if !task.trim().is_empty() {
                self.queued_tasks.push_back(task.clone());
                self.add_history(task);
                self.switch_to_queue_after_tool_end = true;
                self.refresh_status();
                self.push_line(format!(
                    "queued task #{} (will switch after next tool call)",
                    self.queued_tasks.len()
                ));
            }
            return;
        }
        let trimmed = task.trim();
        if trimmed.is_empty() {
            return;
        }
        match trimmed {
            "/exit" | "/quit" => return,
            "/help" => {
                self.show_help();
                return;
            }
            "/clear" => {
                self.lines.clear();
                self.push_line("transcript cleared.");
                return;
            }
            "/tools" => {
                self.show_tool_details = !self.show_tool_details;
                self.push_line(format!(
                    "tool details: {}",
                    if self.show_tool_details { "on" } else { "off" }
                ));
                return;
            }
            "/status" => {
                self.reload_config();
                self.push_line(self.status.clone());
                return;
            }
            "/runs" => {
                self.show_runs();
                return;
            }
            "/last" => {
                self.show_last_run();
                return;
            }
            "/new" => {
                self.opts.session_id = format!("cli-{}", crate::db::new_session_id());
                self.opts.new_session = true;
                self.reload_config();
                self.push_line(format!("new session: {}", self.opts.session_id));
                return;
            }
            "/self-check" => {
                self.spawn_task(self_check_prompt().to_string());
                return;
            }
            _ => {}
        }
        if let Some(session_id) = trimmed.strip_prefix("/inspect").map(str::trim) {
            self.inspect_run((!session_id.is_empty()).then_some(session_id));
            return;
        }
        self.spawn_task(task);
    }

    fn spawn_task(&mut self, task: String) {
        self.push_line(format!("> {}", task.replace('\n', "\n> ")));
        self.add_history(task.clone());
        self.running = true;
        self.switch_to_queue_after_tool_end = false;
        self.run_id = self.run_id.saturating_add(1);
        let run_id = self.run_id;
        self.refresh_status();
        let opts = self.opts.clone();
        let (tx, rx) = mpsc::channel();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.cancel_flag = Some(cancel_flag.clone());
        self.rx = Some(rx);
        thread::spawn(move || {
            let result = run_turn_for_tui(opts, &task, tx.clone(), run_id, cancel_flag);
            let _ = tx.send(TuiMsg::Done { run_id, result });
        });
    }

    fn drain_messages(&mut self) {
        let Some(rx) = self.rx.take() else {
            return;
        };
        let mut keep_rx = true;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                TuiMsg::Event { run_id, event } if run_id == self.run_id => self.push_event(event),
                TuiMsg::Done { run_id, result } if run_id == self.run_id => {
                    self.running = false;
                    self.switch_to_queue_after_tool_end = false;
                    self.cancel_flag = None;
                    self.opts.new_session = false;
                    self.refresh_status();
                    match result {
                        Ok(answer) => {
                            if !answer.trim().is_empty() {
                                self.push_line("");
                                for line in answer.lines() {
                                    self.push_line(line.to_string());
                                }
                            }
                        }
                        Err(err) => self.push_line(format!("error: {err}")),
                    }
                    keep_rx = false;
                    if let Some(next) = self.queued_tasks.pop_front() {
                        self.refresh_status();
                        self.push_line(format!(
                            "starting queued task; remaining={}",
                            self.queued_tasks.len()
                        ));
                        self.spawn_task(next);
                        keep_rx = false;
                    }
                }
                TuiMsg::Event { .. } | TuiMsg::Done { .. } => {}
            }
        }
        if keep_rx {
            self.rx = Some(rx);
        }
    }

    fn push_event(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::ModelTurn { iter, max_iters } => {
                self.push_line(format!("thinking turn {iter}/{max_iters}"));
            }
            AgentEvent::ToolStart {
                name,
                summary,
                args,
            } => {
                self.push_line(format!("tool {name}: {summary}"));
                if self.show_tool_details {
                    for (key, value) in args.iter().take(6) {
                        self.push_line(format!("  {key}: {value}"));
                    }
                }
            }
            AgentEvent::ToolEnd {
                name,
                ok,
                elapsed_ms,
                output_preview,
            } => {
                let status = if ok { "ok" } else { "err" };
                if output_preview.trim().is_empty() {
                    self.push_line(format!("tool {name}: {status} ({elapsed_ms}ms)"));
                } else {
                    self.push_line(format!(
                        "tool {name}: {status} ({elapsed_ms}ms) {output_preview}"
                    ));
                }
                if self.switch_to_queue_after_tool_end && !self.queued_tasks.is_empty() {
                    if let Some(flag) = self.cancel_flag.as_ref() {
                        flag.store(true, Ordering::Relaxed);
                        self.switch_to_queue_after_tool_end = false;
                        self.push_line(
                            "steering applied: switching to queued task at next boundary.",
                        );
                    }
                }
            }
            AgentEvent::Review {
                memory_saved,
                skills_updated,
            } => {
                let skills = if skills_updated.is_empty() {
                    "none".to_string()
                } else {
                    skills_updated.join(",")
                };
                self.push_line(format!(
                    "session review: memory={memory_saved} skills={skills}"
                ));
            }
            AgentEvent::Log { message } => self.push_line(message),
        }
    }

    fn cancel_running(&mut self) {
        if let Some(flag) = self.cancel_flag.as_ref() {
            flag.store(true, Ordering::Relaxed);
        }
        self.running = false;
        self.switch_to_queue_after_tool_end = false;
        self.cancel_flag = None;
        self.rx = None;
        self.run_id = self.run_id.saturating_add(1);
        self.refresh_status();
        self.push_line("cancel requested; Shadow will stop at the next model/tool boundary.");
    }

    fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        match self.history_index {
            None => {
                self.draft_before_history = self.input.clone();
                self.history_index = Some(self.history.len() - 1);
            }
            Some(0) => {}
            Some(idx) => self.history_index = Some(idx - 1),
        }
        if let Some(idx) = self.history_index {
            self.input = self.history[idx].clone();
        }
    }

    fn history_next(&mut self) {
        let Some(idx) = self.history_index else {
            return;
        };
        if idx + 1 >= self.history.len() {
            self.history_index = None;
            self.input = self.draft_before_history.clone();
            self.draft_before_history.clear();
        } else {
            self.history_index = Some(idx + 1);
            self.input = self.history[idx + 1].clone();
        }
    }

    fn add_history(&mut self, task: String) {
        let trimmed = task.trim();
        if trimmed.is_empty() || trimmed.starts_with('/') {
            return;
        }
        if self.history.last().is_some_and(|last| last == trimmed) {
            return;
        }
        self.history.push(trimmed.to_string());
        const MAX_HISTORY: usize = 200;
        if self.history.len() > MAX_HISTORY {
            let drop_count = self.history.len() - MAX_HISTORY;
            self.history.drain(0..drop_count);
        }
        self.history_index = None;
        self.draft_before_history.clear();
        let _ = append_cli_history(&self.config.workdir, trimmed);
    }

    fn show_help(&mut self) {
        self.push_line("commands:");
        self.push_line("  /help        show local CLI commands");
        self.push_line("  /new         start a fresh Shadow session");
        self.push_line("  /self-check  ask Shadow to inspect itself");
        self.push_line("  /status      refresh model/cwd/session status");
        self.push_line("  /runs        list recent sessions");
        self.push_line("  /last        inspect latest session");
        self.push_line("  /inspect ID  inspect one session timeline");
        self.push_line("  /tools       toggle tool argument details");
        self.push_line("  /clear       clear transcript");
        self.push_line("  /exit        quit");
        self.push_line("keys:");
        self.push_line("  Enter submit, Ctrl+J newline, Up/Down history, Ctrl+T tool detail, Ctrl+L clear, Ctrl+C cancel/quit");
    }

    fn show_runs(&mut self) {
        match ShadowDb::open(&self.config.workdir).and_then(|db| db.list_sessions(10)) {
            Ok(rows) if rows.is_empty() => self.push_line("no sessions found."),
            Ok(rows) => {
                self.push_line("recent sessions:");
                for row in rows {
                    self.push_line(format!(
                        "  {}  {}  {}  {}",
                        row.id,
                        row.outcome,
                        row.model,
                        one_line(&row.task, 80)
                    ));
                }
            }
            Err(err) => self.push_line(format!("error: {err}")),
        }
    }

    fn show_last_run(&mut self) {
        self.inspect_run(None);
    }

    fn inspect_run(&mut self, session_id: Option<&str>) {
        let db = match ShadowDb::open(&self.config.workdir) {
            Ok(db) => db,
            Err(err) => {
                self.push_line(format!("error: {err}"));
                return;
            }
        };
        let session = match session_id {
            Some(id) => match db.list_sessions(100) {
                Ok(rows) => rows.into_iter().find(|row| row.id == id),
                Err(err) => {
                    self.push_line(format!("error: {err}"));
                    return;
                }
            },
            None => match db.latest_session() {
                Ok(row) => row,
                Err(err) => {
                    self.push_line(format!("error: {err}"));
                    return;
                }
            },
        };
        let Some(session) = session else {
            self.push_line("session not found.");
            return;
        };
        self.push_line(format!(
            "session {} outcome={} model={}",
            session.id, session.outcome, session.model
        ));
        self.push_line(format!("task: {}", one_line(&session.task, 140)));
        if let Some(summary) = session.summary.as_deref() {
            self.push_line(format!("summary: {}", one_line(summary, 180)));
        }
        match db.list_run_events(&session.id, 200) {
            Ok(events) if events.is_empty() => self.push_line("timeline: no run events."),
            Ok(events) => {
                self.push_line("timeline:");
                for event in events {
                    let name = event.name.unwrap_or_default();
                    let summary = event.summary.unwrap_or_default();
                    self.push_line(format!(
                        "  #{:03} {} {} {}",
                        event.ord,
                        event.event_type,
                        name,
                        one_line(&summary, 140)
                    ));
                }
            }
            Err(err) => self.push_line(format!("error: {err}")),
        }
    }
}

fn run_turn_for_tui(
    opts: LocalCliOpts,
    task: &str,
    tx: mpsc::Sender<TuiMsg>,
    run_id: u64,
    cancel_flag: Arc<AtomicBool>,
) -> Result<String, String> {
    let mut args = opts.args.clone();
    args.task = Some(task.to_string());
    args.session_id = Some(opts.session_id.clone());
    args.quiet = true;
    if !opts.new_session && session_exists(&args, &opts.session_id)? {
        args.resume = Some(opts.session_id.clone());
    } else {
        args.resume = None;
    }
    let config = Config::load(args)?;
    let mut agent = Agent::new(config)?;
    agent.set_cancel_flag(cancel_flag);
    agent.set_event_sink(move |event| {
        let _ = tx.send(TuiMsg::Event { run_id, event });
    });
    agent.run()
}

fn run_tui(opts: LocalCliOpts, config: Config) -> Result<(), String> {
    let _guard = TuiTerminalGuard::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal =
        Terminal::new(backend).map_err(|e| format!("failed to create terminal: {e}"))?;
    let mut app = TuiState::new(opts, config);
    if app.opts.self_check {
        app.start_turn(self_check_prompt().to_string());
    }

    loop {
        app.drain_messages();
        terminal
            .draw(|frame| render_tui(frame, &app))
            .map_err(|e| format!("failed to draw tui: {e}"))?;
        if event::poll(Duration::from_millis(100))
            .map_err(|e| format!("failed to poll terminal event: {e}"))?
        {
            match event::read().map_err(|e| format!("failed to read terminal event: {e}"))? {
                Event::Key(key) => {
                    if handle_tui_key(&mut app, key) {
                        break;
                    }
                }
                Event::Resize(_, _) => {}
                _ => {}
            }
        }
    }
    Ok(())
}

fn handle_tui_key(app: &mut TuiState, key: KeyEvent) -> bool {
    match key {
        KeyEvent {
            code: KeyCode::Char('c'),
            modifiers,
            ..
        } if modifiers.contains(KeyModifiers::CONTROL) => {
            if app.running {
                app.cancel_running();
                false
            } else {
                true
            }
        }
        KeyEvent {
            code: KeyCode::Char('t'),
            modifiers,
            ..
        } if modifiers.contains(KeyModifiers::CONTROL) => {
            app.show_tool_details = !app.show_tool_details;
            app.push_line(format!(
                "tool details: {}",
                if app.show_tool_details { "on" } else { "off" }
            ));
            false
        }
        KeyEvent {
            code: KeyCode::Char('l'),
            modifiers,
            ..
        } if modifiers.contains(KeyModifiers::CONTROL) => {
            app.lines.clear();
            app.push_line("transcript cleared.");
            false
        }
        KeyEvent {
            code: KeyCode::Char('j'),
            modifiers,
            ..
        } if modifiers.contains(KeyModifiers::CONTROL) => {
            app.input.push('\n');
            false
        }
        KeyEvent {
            code: KeyCode::Enter,
            ..
        } => {
            let task = std::mem::take(&mut app.input);
            if matches!(task.trim(), "/exit" | "/quit") && !app.running {
                return true;
            }
            app.start_turn(task);
            false
        }
        KeyEvent {
            code: KeyCode::Backspace,
            ..
        } => {
            app.input.pop();
            false
        }
        KeyEvent {
            code: KeyCode::Esc, ..
        } => {
            app.input.clear();
            app.history_index = None;
            false
        }
        KeyEvent {
            code: KeyCode::Up, ..
        } => {
            if !app.input.contains('\n') {
                app.history_prev();
            }
            false
        }
        KeyEvent {
            code: KeyCode::Down,
            ..
        } => {
            if app.history_index.is_some() {
                app.history_next();
            }
            false
        }
        KeyEvent {
            code: KeyCode::PageUp,
            ..
        } => {
            app.scroll = app.scroll.saturating_add(8);
            false
        }
        KeyEvent {
            code: KeyCode::PageDown,
            ..
        } => {
            app.scroll = app.scroll.saturating_sub(8);
            false
        }
        KeyEvent {
            code: KeyCode::Char(ch),
            modifiers,
            ..
        } if modifiers.is_empty() || modifiers == KeyModifiers::SHIFT => {
            app.input.push(ch);
            false
        }
        _ => false,
    }
}

fn render_tui(frame: &mut ratatui::Frame<'_>, app: &TuiState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(6),
            Constraint::Length(input_height(&app.input)),
        ])
        .split(frame.area());

    let hint = if app.running {
        "running · Ctrl+C cancel · Enter queues next step"
    } else {
        "Enter submit · Ctrl+J newline · Up/Down history · Ctrl+T tool detail · Esc clear · PgUp/PgDn scroll · /new · /self-check · /exit"
    };
    let status = Paragraph::new(vec![
        Line::from(vec![
            Span::styled(
                "Shadow ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(&app.status),
        ]),
        Line::from(Span::styled(hint, Style::default().fg(Color::DarkGray))),
    ]);
    frame.render_widget(status, chunks[0]);

    let visible_lines = app
        .lines
        .iter()
        .map(|line| Line::from(line.clone()))
        .collect::<Vec<_>>();
    let transcript_inner_height = chunks[1].height as usize;
    let bottom_scroll = app.lines.len().saturating_sub(transcript_inner_height);
    let scroll_y = bottom_scroll.saturating_sub(app.scroll as usize) as u16;
    let transcript = Paragraph::new(visible_lines)
        .wrap(Wrap { trim: false })
        .scroll((scroll_y, 0));
    frame.render_widget(transcript, chunks[1]);

    let input = Paragraph::new(app.input.as_str())
        .block(Block::default().borders(Borders::TOP))
        .wrap(Wrap { trim: false });
    frame.render_widget(input, chunks[2]);
    let cursor_line = app.input.lines().count().saturating_sub(1) as u16;
    let cursor_col = app.input.lines().next_back().unwrap_or("").chars().count() as u16;
    frame.set_cursor_position(Position::new(
        chunks[2].x + cursor_col.min(chunks[2].width.saturating_sub(1)),
        chunks[2].y + 1 + cursor_line.min(chunks[2].height.saturating_sub(2)),
    ));
}

fn input_height(input: &str) -> u16 {
    let lines = input.lines().count().max(1) as u16;
    (lines + 1).clamp(2, 10)
}

struct TuiTerminalGuard;

impl TuiTerminalGuard {
    fn enter() -> Result<Self, String> {
        terminal::enable_raw_mode().map_err(|e| format!("failed to enable raw mode: {e}"))?;
        execute!(io::stdout(), EnterAlternateScreen)
            .map_err(|e| format!("failed to enter alternate screen: {e}"))?;
        Ok(Self)
    }
}

impl Drop for TuiTerminalGuard {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
    }
}

fn cli_history_path(workdir: &Path) -> PathBuf {
    workdir.join(".shadow").join("cli_history.txt")
}

fn load_cli_history(workdir: &Path) -> Vec<String> {
    let path = cli_history_path(workdir);
    let Ok(file) = fs::File::open(path) else {
        return Vec::new();
    };
    let reader = io::BufReader::new(file);
    let mut out = reader
        .lines()
        .map_while(Result::ok)
        .map(|line| line.trim().replace("\\n", "\n"))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>();
    const MAX_HISTORY: usize = 200;
    if out.len() > MAX_HISTORY {
        let drop_count = out.len() - MAX_HISTORY;
        out.drain(0..drop_count);
    }
    out
}

fn append_cli_history(workdir: &Path, line: &str) -> Result<(), String> {
    let path = cli_history_path(workdir);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("failed to create cli history dir: {e}"))?;
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("failed to open cli history: {e}"))?;
    writeln!(file, "{}", line.replace('\n', "\\n"))
        .map_err(|e| format!("failed to append cli history: {e}"))
}

fn one_line(text: &str, max_chars: usize) -> String {
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() <= max_chars {
        return compact;
    }
    let mut out = compact.chars().take(max_chars).collect::<String>();
    out.push_str("...");
    out
}

fn session_exists(args: &Args, session_id: &str) -> Result<bool, String> {
    let mut startup_args = args.clone();
    startup_args.task = Some("Shadow CLI session lookup".to_string());
    startup_args.resume = None;
    let config = Config::load(startup_args)?;
    ShadowDb::open(&config.workdir)?.has_session(session_id)
}

fn self_check_prompt() -> &'static str {
    "检修 Shadow 自己：检查 shadow-agent.service、shadow-forge.service、最近日志、Forge health、RSS cron 和 RSS task 状态。不要修改代码；如发现需要演进，创建 evolution request，并给出下一步建议。"
}

fn persist_operational_context(workdir: &PathBuf, session_id: &str) -> Result<(), String> {
    let db = ShadowDb::open(workdir)?;
    let facts = [
        "Shadow local CLI is available as `shadow-agent cli`; it talks to the same core Agent loop and persists sessions in SQLite.",
        "shadow-agent.service is the active Discord gateway service. shadow-gateway.service is an old disabled service and must not be used as the gateway health source.",
        "shadow-forge.service is the local Forge upgrade service at http://127.0.0.1:8787.",
        "RSS cron runs scripts/rss-digest.sh, which invokes the Rhai rss-digest-operations skill, updates .shadow/rss_tasks last_run_ms, and sends to DISCORD_HOME_CHANNEL.",
    ];
    for fact in facts {
        db.remember(
            fact,
            "shadow,cli,operations",
            "operational_fact",
            5,
            Some(session_id),
        )?;
    }
    Ok(())
}

impl LocalCliOpts {
    fn parse(argv: Vec<String>) -> Result<Self, String> {
        let mut agent_argv = Vec::new();
        let mut session_id = "cli-local".to_string();
        let mut new_session = false;
        let mut self_check = false;
        let mut once = None;
        let mut session_explicit = false;
        let mut i = 0;
        while i < argv.len() {
            match argv[i].as_str() {
                "-h" | "--help" => return Err(help()),
                "--session" | "--session-id" => {
                    i += 1;
                    session_id = required(&argv, i, "--session")?;
                    session_explicit = true;
                }
                "--new" => new_session = true,
                "--self-check" => self_check = true,
                "--once" => {
                    i += 1;
                    once = Some(required(&argv, i, "--once")?);
                }
                "--" => {
                    if i + 1 < argv.len() {
                        once = Some(argv[i + 1..].join(" "));
                    }
                    break;
                }
                other if other.starts_with('-') => {
                    agent_argv.push(argv[i].clone());
                    if takes_value(other) {
                        i += 1;
                        agent_argv.push(required(&argv, i, other)?);
                    }
                }
                _ => {
                    once = Some(argv[i..].join(" "));
                    break;
                }
            }
            i += 1;
        }
        if new_session && !session_explicit {
            session_id = format!("cli-{}", crate::db::new_session_id());
        }
        let mut args = Args::parse(agent_argv)?;
        args.session_id = Some(session_id.clone());
        args.resume = if new_session {
            None
        } else {
            Some(session_id.clone())
        };
        args.commands.get_or_insert_with(|| "all".to_string());
        args.files.get_or_insert_with(|| "all".to_string());
        args.no_read_guard = true;
        if args.max_iters == 30 {
            args.max_iters = 20;
        }
        Ok(Self {
            args,
            session_id,
            new_session,
            self_check,
            once,
        })
    }
}

fn takes_value(flag: &str) -> bool {
    matches!(
        flag,
        "--base-url"
            | "--config"
            | "--api-key"
            | "--model"
            | "--workdir"
            | "-C"
            | "--max-iters"
            | "--trajectory"
            | "--report"
            | "--context-chars"
            | "--files"
            | "--commands"
    )
}

fn required(argv: &[String], idx: usize, flag: &str) -> Result<String, String> {
    argv.get(idx)
        .cloned()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{flag} requires a value"))
}

fn help() -> String {
    "shadow-agent cli [--session ID] [--new] [--self-check] [--once TEXT] [AGENT_FLAGS] [TEXT]\n\
     Examples:\n\
       shadow-agent cli\n\
       shadow-agent cli --self-check\n\
       shadow-agent cli --once \"检查 Shadow 状态\"\n\
       shadow-agent cli --session cli-local \"跑一次 RSS 并发检查\""
        .to_string()
}
