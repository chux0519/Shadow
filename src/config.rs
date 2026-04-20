use std::{
    collections::HashMap,
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use serde::Deserialize;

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
    pub http_proxy: Option<String>,
    pub no_proxy: Vec<String>,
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

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ShadowConfigFile {
    pub model: Option<ModelSection>,
    pub network: Option<NetworkSection>,
    pub agent: Option<AgentSection>,
    pub tools: Option<ToolsSection>,
    pub gateway: Option<GatewaySection>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct NetworkSection {
    pub proxy: Option<String>,
    pub proxy_env: Option<String>,
    pub no_proxy: Option<Vec<String>>,
    pub no_proxy_env: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ModelSection {
    pub provider: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub api_key_env: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct AgentSection {
    pub workdir: Option<String>,
    pub max_iters: Option<usize>,
    pub context_chars: Option<usize>,
    pub quiet: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ToolsSection {
    pub files: Option<String>,
    pub commands: Option<String>,
    pub read_guard: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct GatewaySection {
    pub session_prefix: Option<String>,
    pub discord: Option<DiscordGatewaySection>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DiscordGatewaySection {
    pub enabled: Option<bool>,
    pub token: Option<String>,
    pub token_env: Option<String>,
    pub home_channel: Option<String>,
    pub home_channel_name: Option<String>,
    pub allowed_users: Option<Vec<String>>,
    pub allow_bots: Option<bool>,
    pub require_mention: Option<bool>,
}

impl Config {
    pub fn load(args: Args) -> Result<Self, String> {
        let file_config = ShadowConfigFile::load(args.config.as_deref())?;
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
                .or_else(|| file_config.model.as_ref().and_then(|m| m.base_url.clone()))
                .or_else(|| Some("http://192.168.1.9:1234/v1".to_string())),
        );
        let file_api_key = file_config
            .model
            .as_ref()
            .and_then(resolve_api_key_from_model);
        let api_key = first_some(
            args.api_key,
            env_or_file("OPENAI_API_KEY", &env_file)
                .or_else(|| file_api_key)
                .or_else(|| Some("lm-studio".to_string())),
        );
        let model = first_some(
            args.model,
            env_or_file("OPENAI_API_MODEL", &env_file)
                .or_else(|| file_config.model.as_ref().and_then(|m| m.model.clone())),
        )
        .unwrap_or_else(|| "qwen3.5-9b".to_string());
        let http_proxy = env_or_file("SHADOW_HTTP_PROXY", &env_file)
            .or_else(|| env_or_file("SHADOW_PROXY", &env_file))
            .or_else(|| {
                file_config
                    .network
                    .as_ref()
                    .and_then(|n| n.proxy_env.as_deref())
                    .and_then(|key| env_or_file(key, &env_file).or_else(|| env::var(key).ok()))
            })
            .or_else(|| file_config.network.as_ref().and_then(|n| n.proxy.clone()))
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let no_proxy = env_or_file("SHADOW_NO_PROXY", &env_file)
            .or_else(|| env_or_file("NO_PROXY", &env_file))
            .or_else(|| {
                file_config
                    .network
                    .as_ref()
                    .and_then(|n| n.no_proxy_env.as_deref())
                    .and_then(|key| env_or_file(key, &env_file).or_else(|| env::var(key).ok()))
            })
            .map(|raw| split_csv(&raw))
            .or_else(|| {
                file_config
                    .network
                    .as_ref()
                    .and_then(|n| n.no_proxy.clone())
            })
            .unwrap_or_default();

        let file_files = file_config.tools.as_ref().and_then(|t| t.files.as_deref());
        let file_commands = file_config
            .tools
            .as_ref()
            .and_then(|t| t.commands.as_deref());
        let files_policy = parse_files_policy(args.files.as_deref().or(file_files), args.yolo)?;
        let commands_policy =
            parse_commands_policy(args.commands.as_deref().or(file_commands), args.yolo)?;

        let config_workdir = file_config.agent.as_ref().and_then(|a| a.workdir.clone());
        let workdir = match args.workdir.or(config_workdir) {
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
            http_proxy,
            no_proxy,
            workdir,
            max_iters: if args.max_iters != 30 {
                args.max_iters
            } else {
                file_config
                    .agent
                    .as_ref()
                    .and_then(|a| a.max_iters)
                    .unwrap_or(args.max_iters)
            }
            .max(1),
            session_id: args
                .session_id
                .or_else(|| args.resume.clone())
                .unwrap_or_else(db::new_session_id),
            resume_session_id: args.resume,
            trajectory: args.trajectory.map(PathBuf::from),
            report: args.report.map(PathBuf::from),
            context_chars: if args.context_chars != 220_000 {
                args.context_chars
            } else {
                file_config
                    .agent
                    .as_ref()
                    .and_then(|a| a.context_chars)
                    .unwrap_or(args.context_chars)
            }
            .max(20_000),
            files_policy,
            commands_policy,
            read_guard: if args.no_read_guard {
                false
            } else {
                file_config
                    .tools
                    .as_ref()
                    .and_then(|t| t.read_guard)
                    .unwrap_or(true)
            },
            quiet: args.quiet
                || file_config
                    .agent
                    .as_ref()
                    .and_then(|a| a.quiet)
                    .unwrap_or(false),
        })
    }
}

impl ShadowConfigFile {
    pub fn load(path: Option<&str>) -> Result<Self, String> {
        let Some(path) = resolve_config_path(path) else {
            return Ok(Self::default());
        };
        let content = fs::read_to_string(&path)
            .map_err(|e| format!("failed to read config {}: {e}", path.display()))?;
        toml::from_str(&content)
            .map_err(|e| format!("failed to parse config {}: {e}", path.display()))
    }
}

fn resolve_config_path(path: Option<&str>) -> Option<PathBuf> {
    if let Some(path) = path.filter(|p| !p.trim().is_empty()) {
        return Some(PathBuf::from(path));
    }
    if let Ok(path) = env::var("SHADOW_CONFIG") {
        if !path.trim().is_empty() {
            return Some(PathBuf::from(path));
        }
    }
    for candidate in ["shadow.toml", ".shadow/config.toml"] {
        let path = PathBuf::from(candidate);
        if path.exists() {
            return Some(path);
        }
    }
    None
}

fn resolve_api_key_from_model(model: &ModelSection) -> Option<String> {
    model
        .api_key_env
        .as_deref()
        .and_then(|key| env::var(key).ok())
        .filter(|v| !v.trim().is_empty())
        .or_else(|| model.api_key.clone())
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

fn split_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(ToOwned::to_owned)
        .collect()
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

    #[test]
    fn loads_shadow_toml_config() {
        let dir = std::env::temp_dir().join(format!(
            "shadow-agent-config-{}-{}",
            std::process::id(),
            crate::db::new_session_id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("shadow.toml");
        fs::write(
            &config_path,
            r#"
            [model]
            provider = "lmstudio"
            base_url = "http://localhost:1234/v1"
            model = "local-test"

            [agent]
            workdir = "."
            max_iters = 12
            context_chars = 50000
            quiet = true

            [tools]
            files = "all"
            commands = "git,cargo"
            read_guard = false

            [gateway]
            session_prefix = "test-discord"

            [gateway.discord]
            token_env = "DISCORD_BOT_TOKEN"
            home_channel = "999"
            home_channel_name = "Home"
            allowed_users = ["123", "456"]
            allow_bots = true
            require_mention = false
            "#,
        )
        .unwrap();
        let loaded = ShadowConfigFile::load(Some(config_path.to_str().unwrap())).unwrap();
        assert_eq!(
            loaded.model.as_ref().and_then(|m| m.model.as_deref()),
            Some("local-test")
        );
        assert_eq!(
            loaded
                .gateway
                .as_ref()
                .and_then(|g| g.discord.as_ref())
                .and_then(|d| d.home_channel.as_deref()),
            Some("999")
        );
        assert_eq!(
            loaded
                .gateway
                .as_ref()
                .and_then(|g| g.discord.as_ref())
                .and_then(|d| d.allowed_users.as_ref())
                .unwrap()
                .len(),
            2
        );
        fs::remove_dir_all(dir).ok();
    }
}
