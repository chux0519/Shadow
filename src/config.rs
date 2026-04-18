use std::{
    collections::HashMap,
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use crate::{cli::Args, db};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilesPolicy {
    Some,
    All,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandsPolicy {
    All,
    None,
    Whitelist(Vec<String>),
}

#[derive(Debug, Clone)]
pub struct Config {
    pub task: String,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub workdir: PathBuf,
    pub max_iters: usize,
    pub session_id: String,
    pub resume_session_id: Option<String>,
    pub trajectory: Option<PathBuf>,
    pub report: Option<PathBuf>,
    pub context_chars: usize,
    pub files_policy: FilesPolicy,
    pub commands_policy: CommandsPolicy,
    pub read_guard: bool,
    pub quiet: bool,
}

impl Config {
    pub fn load(args: Args) -> Result<Self, String> {
        let env_file =
            load_dotenv(Path::new(".env")).map_err(|e| format!("failed to load .env: {e}"))?;

        let task = match args.task {
            Some(task) if !task.trim().is_empty() => task,
            _ => read_stdin_task().map_err(|e| format!("failed to read stdin task: {e}"))?,
        };
        if task.trim().is_empty() {
            return Err("missing TASK; pass a prompt argument or pipe stdin".into());
        }

        let base_url = first_some(
            args.base_url,
            env_or_file("OPENAI_API_BASE_URL", &env_file)
                .or_else(|| env_or_file("OPENAI_BASE_URL", &env_file))
                .or_else(|| Some("http://192.168.1.9:1234/v1".to_string())),
        );
        let api_key = first_some(
            args.api_key,
            env_or_file("OPENAI_API_KEY", &env_file).or_else(|| Some("lm-studio".to_string())),
        );
        let model = first_some(args.model, env_or_file("OPENAI_API_MODEL", &env_file))
            .unwrap_or_else(|| "qwen3.5-9b".to_string());

        let files_policy = parse_files_policy(args.files.as_deref(), args.yolo)?;
        let commands_policy = parse_commands_policy(args.commands.as_deref(), args.yolo)?;

        let workdir = match args.workdir {
            Some(raw) => PathBuf::from(raw),
            None => {
                env::current_dir().map_err(|e| format!("failed to get current directory: {e}"))?
            }
        }
        .canonicalize()
        .map_err(|e| format!("failed to resolve workdir: {e}"))?;

        Ok(Self {
            task,
            base_url: trim_trailing_slash(&base_url.ok_or("missing base URL")?),
            api_key: api_key.unwrap_or_default(),
            model,
            workdir,
            max_iters: args.max_iters.max(1),
            session_id: args
                .session_id
                .or_else(|| args.resume.clone())
                .unwrap_or_else(db::new_session_id),
            resume_session_id: args.resume,
            trajectory: args.trajectory.map(PathBuf::from),
            report: args.report.map(PathBuf::from),
            context_chars: args.context_chars.max(20_000),
            files_policy,
            commands_policy,
            read_guard: !args.no_read_guard,
            quiet: args.quiet,
        })
    }
}

fn parse_files_policy(raw: Option<&str>, yolo: bool) -> Result<FilesPolicy, String> {
    match raw.unwrap_or(if yolo { "all" } else { "some" }) {
        "some" => Ok(FilesPolicy::Some),
        "all" => Ok(FilesPolicy::All),
        "none" => Ok(FilesPolicy::None),
        other => Err(format!(
            "invalid --files value {other:?}; expected some, all, or none"
        )),
    }
}

fn parse_commands_policy(raw: Option<&str>, yolo: bool) -> Result<CommandsPolicy, String> {
    let raw = raw.unwrap_or(if yolo { "all" } else { "all" });
    match raw {
        "all" => Ok(CommandsPolicy::All),
        "none" => Ok(CommandsPolicy::None),
        "ask" => {
            Err("--commands ask is not implemented yet; use all, none, or a comma whitelist".into())
        }
        other => {
            let items = other
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>();
            if items.is_empty() {
                Err("--commands whitelist is empty".into())
            } else {
                Ok(CommandsPolicy::Whitelist(items))
            }
        }
    }
}

fn first_some<T>(a: Option<T>, b: Option<T>) -> Option<T> {
    a.or(b)
}

fn trim_trailing_slash(s: &str) -> String {
    s.trim().trim_end_matches('/').to_string()
}

fn env_or_file(key: &str, file: &HashMap<String, String>) -> Option<String> {
    env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| file.get(key).cloned())
}

fn read_stdin_task() -> io::Result<String> {
    let mut buf = String::new();
    io::stdin().read_to_string(&mut buf)?;
    Ok(buf)
}

pub fn load_dotenv(path: &Path) -> io::Result<HashMap<String, String>> {
    let mut out = HashMap::new();
    if !path.exists() {
        return Ok(out);
    }
    let content = fs::read_to_string(path)?;
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        out.insert(key.to_string(), unquote(value.trim()));
    }
    Ok(out)
}

fn unquote(value: &str) -> String {
    let bytes = value.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        value[1..value.len() - 1].to_string()
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_export_dotenv_lines() {
        let p =
            std::env::temp_dir().join(format!("shadow-agent-dotenv-{}.env", std::process::id()));
        fs::write(
            &p,
            "export OPENAI_API_MODEL='local-model'\nOPENAI_API_KEY=abc\n# nope\n",
        )
        .unwrap();
        let parsed = load_dotenv(&p).unwrap();
        fs::remove_file(&p).ok();
        assert_eq!(parsed.get("OPENAI_API_MODEL").unwrap(), "local-model");
        assert_eq!(parsed.get("OPENAI_API_KEY").unwrap(), "abc");
    }
}
