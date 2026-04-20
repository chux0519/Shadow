#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub task: Option<String>,
    pub config: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub model: Option<String>,
    pub workdir: Option<String>,
    pub max_iters: usize,
    pub trajectory: Option<String>,
    pub report: Option<String>,
    pub session_id: Option<String>,
    pub resume: Option<String>,
    pub context_chars: usize,
    pub files: Option<String>,
    pub commands: Option<String>,
    pub yolo: bool,
    pub no_read_guard: bool,
    pub quiet: bool,
    pub list_tools: bool,
    pub list_sessions: bool,
    pub version: bool,
}

impl Args {
    pub fn parse(argv: Vec<String>) -> Result<Self, String> {
        let mut out = Self {
            task: None,
            config: None,
            base_url: None,
            api_key: None,
            model: None,
            workdir: None,
            max_iters: 30,
            trajectory: None,
            report: None,
            session_id: None,
            resume: None,
            context_chars: 220_000,
            files: None,
            commands: None,
            yolo: false,
            no_read_guard: false,
            quiet: false,
            list_tools: false,
            list_sessions: false,
            version: false,
        };

        let mut i = 0;
        while i < argv.len() {
            let arg = &argv[i];
            match arg.as_str() {
                "-h" | "--help" => return Err(help_text()),
                "--base-url" => {
                    i += 1;
                    out.base_url = Some(required_value(&argv, i, "--base-url")?);
                }
                "--config" => {
                    i += 1;
                    out.config = Some(required_value(&argv, i, "--config")?);
                }
                "--api-key" => {
                    i += 1;
                    out.api_key = Some(required_value(&argv, i, "--api-key")?);
                }
                "--model" => {
                    i += 1;
                    out.model = Some(required_value(&argv, i, "--model")?);
                }
                "--workdir" | "-C" => {
                    i += 1;
                    out.workdir = Some(required_value(&argv, i, "--workdir")?);
                }
                "--max-iters" => {
                    i += 1;
                    let raw = required_value(&argv, i, "--max-iters")?;
                    out.max_iters = raw
                        .parse::<usize>()
                        .map_err(|_| format!("--max-iters must be an integer, got {raw:?}"))?;
                }
                "--trajectory" => {
                    i += 1;
                    out.trajectory = Some(required_value(&argv, i, "--trajectory")?);
                }
                "--report" => {
                    i += 1;
                    out.report = Some(required_value(&argv, i, "--report")?);
                }
                "--session-id" => {
                    i += 1;
                    out.session_id = Some(required_value(&argv, i, "--session-id")?);
                }
                "--resume" => {
                    i += 1;
                    out.resume = Some(required_value(&argv, i, "--resume")?);
                }
                "--context-chars" => {
                    i += 1;
                    let raw = required_value(&argv, i, "--context-chars")?;
                    out.context_chars = raw
                        .parse::<usize>()
                        .map_err(|_| format!("--context-chars must be an integer, got {raw:?}"))?;
                }
                "--files" => {
                    i += 1;
                    out.files = Some(required_value(&argv, i, "--files")?);
                }
                "--commands" => {
                    i += 1;
                    out.commands = Some(required_value(&argv, i, "--commands")?);
                }
                "--yolo" => out.yolo = true,
                "--no-read-guard" => out.no_read_guard = true,
                "--quiet" | "-q" => out.quiet = true,
                "--list-tools" => out.list_tools = true,
                "--list-sessions" => out.list_sessions = true,
                "--version" | "-V" => out.version = true,
                _ if arg.starts_with('-') => {
                    return Err(format!("unknown flag: {arg}\n\n{}", help_text()));
                }
                _ => {
                    let task = argv[i..].join(" ");
                    out.task = Some(task);
                    break;
                }
            }
            i += 1;
        }

        Ok(out)
    }
}

fn required_value(argv: &[String], idx: usize, flag: &str) -> Result<String, String> {
    argv.get(idx)
        .cloned()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{flag} requires a value"))
}

pub fn help_text() -> String {
    "shadow-agent [FLAGS] [TASK]\n\
     shadow-agent gateway discord [GATEWAY_FLAGS]\n\n\
     Flags:\n\
       --base-url URL       OpenAI-compatible base URL, default from OPENAI_API_BASE_URL\n\
       --config PATH        Config file, default shadow.toml or .shadow/config.toml\n\
       --api-key KEY        API key, default from OPENAI_API_KEY\n\
       --model MODEL        Model name, default from OPENAI_API_MODEL\n\
       -C, --workdir DIR    Workspace for tools, default current directory\n\
       --max-iters N        Max model/tool loop iterations, default 30\n\
       --context-chars N    Approximate context budget before cheap compaction\n\
       --trajectory PATH    Append ShareGPT-style JSONL trajectory\n\
       --report PATH        Write structured JSON telemetry report\n\
       --session-id ID      Override generated SQLite session id\n\
       --resume ID          Continue from a saved SQLite session\n\
       --files MODE         Filesystem policy: some, all, none\n\
       --commands MODE      Command policy: all, none, or comma whitelist\n\
       --yolo               Shorthand for --files all --commands all\n\
       --no-read-guard      Allow writing existing files before reading them\n\
       -q, --quiet          Hide progress logs\n\
       --list-tools         Print tool schemas as JSON and exit\n\
       --list-sessions      Print recent SQLite sessions and exit\n\
       -V, --version        Print version and exit\n\
       -h, --help           Show this help\n"
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_task_and_flags() {
        let args = Args::parse(vec![
            "--model".into(),
            "m".into(),
            "--max-iters".into(),
            "7".into(),
            "do".into(),
            "work".into(),
        ])
        .unwrap();
        assert_eq!(args.model.as_deref(), Some("m"));
        assert_eq!(args.config.as_deref(), None);
        assert_eq!(args.max_iters, 7);
        assert_eq!(args.task.as_deref(), Some("do work"));
    }

    #[test]
    fn parses_session_flags() {
        let args = Args::parse(vec![
            "--session-id".into(),
            "s1".into(),
            "--resume".into(),
            "s0".into(),
            "--list-sessions".into(),
            "continue".into(),
        ])
        .unwrap();
        assert_eq!(args.session_id.as_deref(), Some("s1"));
        assert_eq!(args.resume.as_deref(), Some("s0"));
        assert!(args.list_sessions);
        assert_eq!(args.task.as_deref(), Some("continue"));
    }
}
