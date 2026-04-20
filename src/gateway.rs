use std::{collections::HashSet, env, path::Path};

use crate::{
    cli::Args,
    config::{self, ShadowConfigFile},
};

#[cfg(feature = "discord")]
use std::path::PathBuf;

#[cfg(feature = "discord")]
use crate::{agent::Agent, config::Config, db::ShadowDb};

#[derive(Debug, Clone)]
pub struct GatewayArgs {
    pub platform: String,
    pub token: Option<String>,
    pub allowed_users: HashSet<u64>,
    pub allow_bots: bool,
    pub require_mention: bool,
    pub home_channel: Option<String>,
    pub home_channel_name: Option<String>,
    pub session_prefix: String,
    pub agent_args: Args,
}

pub fn run(argv: Vec<String>) -> Result<(), String> {
    let args = GatewayArgs::parse(argv)?;
    match args.platform.as_str() {
        "discord" => run_discord(args),
        other => Err(format!(
            "unknown gateway platform {other:?}; currently supported: discord"
        )),
    }
}

impl GatewayArgs {
    pub fn parse(argv: Vec<String>) -> Result<Self, String> {
        let mut iter = argv.into_iter();
        let Some(platform) = iter.next() else {
            return Err(gateway_help());
        };
        if platform == "-h" || platform == "--help" {
            return Err(gateway_help());
        }

        let mut args = Args::parse(Vec::new())?;
        args.max_iters = 40;
        args.quiet = true;

        let rest = iter.collect::<Vec<_>>();
        if rest.iter().any(|arg| arg == "-h" || arg == "--help") {
            return Err(gateway_help());
        }
        let mut config_path: Option<String> = None;
        let mut scan = 0;
        while scan < rest.len() {
            match rest[scan].as_str() {
                "--config" => {
                    scan += 1;
                    config_path = Some(required(&rest, scan, "--config")?);
                }
                _ => {}
            }
            scan += 1;
        }
        args.config = config_path.clone();
        let file_config = ShadowConfigFile::load(config_path.as_deref())?;
        let discord_config = file_config
            .gateway
            .as_ref()
            .and_then(|gateway| gateway.discord.as_ref());
        let gateway_config = file_config.gateway.as_ref();
        let env_file = config::load_dotenv(Path::new(".env"))
            .map_err(|e| format!("failed to load .env: {e}"))?;
        let mut token = env_or_file("DISCORD_BOT_TOKEN", &env_file)
            .or_else(|| env_or_file("DISCORD_TOKEN", &env_file))
            .or_else(|| {
                discord_config
                    .and_then(|cfg| cfg.token_env.as_deref())
                    .and_then(|key| env::var(key).ok())
                    .filter(|value| !value.trim().is_empty())
            })
            .or_else(|| discord_config.and_then(|cfg| cfg.token.clone()));
        let mut allowed_users = parse_allowed_users(
            env_or_file("DISCORD_ALLOWED_USERS", &env_file)
                .as_deref()
                .unwrap_or(""),
        )?;
        if allowed_users.is_empty() {
            if let Some(items) = discord_config.and_then(|cfg| cfg.allowed_users.as_ref()) {
                allowed_users = parse_allowed_users(&items.join(","))?;
            }
        }
        let mut allow_bots = parse_bool(
            env_or_file("DISCORD_ALLOW_BOTS", &env_file)
                .as_deref()
                .unwrap_or("false"),
        )?;
        if env_or_file("DISCORD_ALLOW_BOTS", &env_file).is_none() {
            if let Some(value) = discord_config.and_then(|cfg| cfg.allow_bots) {
                allow_bots = value;
            }
        }
        let mut require_mention = parse_bool(
            env_or_file("DISCORD_REQUIRE_MENTION", &env_file)
                .as_deref()
                .unwrap_or("true"),
        )?;
        if env_or_file("DISCORD_REQUIRE_MENTION", &env_file).is_none() {
            if let Some(value) = discord_config.and_then(|cfg| cfg.require_mention) {
                require_mention = value;
            }
        }
        let mut home_channel = env_or_file("DISCORD_HOME_CHANNEL", &env_file)
            .or_else(|| discord_config.and_then(|cfg| cfg.home_channel.clone()));
        let mut home_channel_name = env_or_file("DISCORD_HOME_CHANNEL_NAME", &env_file)
            .or_else(|| discord_config.and_then(|cfg| cfg.home_channel_name.clone()));
        let mut session_prefix = env_or_file("SHADOW_DISCORD_SESSION_PREFIX", &env_file)
            .or_else(|| gateway_config.and_then(|cfg| cfg.session_prefix.clone()))
            .unwrap_or_else(|| "discord".to_string());

        let mut i = 0;
        while i < rest.len() {
            match rest[i].as_str() {
                "-h" | "--help" => return Err(gateway_help()),
                "--config" => {
                    i += 1;
                    let _ = required(&rest, i, "--config")?;
                }
                "--token" => {
                    i += 1;
                    token = Some(required(&rest, i, "--token")?);
                }
                "--allowed-users" => {
                    i += 1;
                    allowed_users = parse_allowed_users(&required(&rest, i, "--allowed-users")?)?;
                }
                "--allow-bots" => allow_bots = true,
                "--require-mention" => {
                    i += 1;
                    require_mention = parse_bool(&required(&rest, i, "--require-mention")?)?;
                }
                "--home-channel" => {
                    i += 1;
                    home_channel = Some(required(&rest, i, "--home-channel")?);
                }
                "--home-channel-name" => {
                    i += 1;
                    home_channel_name = Some(required(&rest, i, "--home-channel-name")?);
                }
                "--session-prefix" => {
                    i += 1;
                    session_prefix = required(&rest, i, "--session-prefix")?;
                }
                "--base-url" => {
                    i += 1;
                    args.base_url = Some(required(&rest, i, "--base-url")?);
                }
                "--api-key" => {
                    i += 1;
                    args.api_key = Some(required(&rest, i, "--api-key")?);
                }
                "--model" => {
                    i += 1;
                    args.model = Some(required(&rest, i, "--model")?);
                }
                "--workdir" | "-C" => {
                    i += 1;
                    args.workdir = Some(required(&rest, i, "--workdir")?);
                }
                "--max-iters" => {
                    i += 1;
                    let raw = required(&rest, i, "--max-iters")?;
                    args.max_iters = raw
                        .parse::<usize>()
                        .map_err(|_| format!("--max-iters must be an integer, got {raw:?}"))?;
                }
                "--context-chars" => {
                    i += 1;
                    let raw = required(&rest, i, "--context-chars")?;
                    args.context_chars = raw
                        .parse::<usize>()
                        .map_err(|_| format!("--context-chars must be an integer, got {raw:?}"))?;
                }
                "--files" => {
                    i += 1;
                    args.files = Some(required(&rest, i, "--files")?);
                }
                "--commands" => {
                    i += 1;
                    args.commands = Some(required(&rest, i, "--commands")?);
                }
                "--yolo" => args.yolo = true,
                "--no-read-guard" => args.no_read_guard = true,
                other => {
                    return Err(format!(
                        "unknown gateway flag: {other}\n\n{}",
                        gateway_help()
                    ));
                }
            }
            i += 1;
        }

        if token.as_deref().unwrap_or("").trim().is_empty() {
            return Err("missing Discord bot token; set DISCORD_BOT_TOKEN or pass --token".into());
        }
        session_prefix = slugish(&session_prefix);
        if session_prefix.is_empty() {
            session_prefix = "discord".into();
        }
        home_channel = home_channel
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        home_channel_name = home_channel_name
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());

        Ok(Self {
            platform,
            token,
            allowed_users,
            allow_bots,
            require_mention,
            home_channel,
            home_channel_name,
            session_prefix,
            agent_args: args,
        })
    }
}

#[cfg(feature = "discord")]
fn build_agent_config(
    args: &GatewayArgs,
    task: String,
    session_id: String,
) -> Result<Config, String> {
    let mut agent_args = args.agent_args.clone();
    agent_args.task = Some(task);
    agent_args.session_id = Some(session_id.clone());
    let workdir = agent_args
        .workdir
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
        .canonicalize()
        .map_err(|e| format!("failed to resolve workdir: {e}"))?;
    let db = ShadowDb::open(&workdir)?;
    if db.has_session(&session_id)? {
        agent_args.resume = Some(session_id);
    }
    Config::load(agent_args)
}

#[cfg(feature = "discord")]
fn run_agent_once(args: GatewayArgs, task: String, session_id: String) -> String {
    match build_agent_config(&args, task, session_id).and_then(Agent::new) {
        Ok(mut agent) => match agent.run() {
            Ok(answer) => answer,
            Err(err) => format!("Shadow error: {err}"),
        },
        Err(err) => format!("Shadow config error: {err}"),
    }
}

#[cfg(feature = "discord")]
fn gateway_workdir(args: &GatewayArgs) -> Result<PathBuf, String> {
    args.agent_args
        .workdir
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
        .canonicalize()
        .map_err(|e| format!("failed to resolve workdir: {e}"))
}

fn required(argv: &[String], idx: usize, flag: &str) -> Result<String, String> {
    argv.get(idx)
        .cloned()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{flag} requires a value"))
}

fn env_or_file(key: &str, file: &std::collections::HashMap<String, String>) -> Option<String> {
    env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| file.get(key).cloned())
}

fn parse_allowed_users(raw: &str) -> Result<HashSet<u64>, String> {
    let mut out = HashSet::new();
    for item in raw
        .split(',')
        .map(clean_discord_id)
        .filter(|s| !s.is_empty())
    {
        let id = item
            .parse::<u64>()
            .map_err(|_| format!("Discord allowed user must be a numeric id, got {item:?}"))?;
        out.insert(id);
    }
    Ok(out)
}

fn clean_discord_id(raw: &str) -> String {
    raw.trim()
        .trim_start_matches("user:")
        .trim_start_matches("<@!")
        .trim_start_matches("<@")
        .trim_end_matches('>')
        .trim()
        .to_string()
}

fn parse_bool(raw: &str) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        other => Err(format!("invalid boolean value {other:?}")),
    }
}

fn slugish(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

fn gateway_help() -> String {
    "shadow-agent gateway discord [FLAGS]\n\n\
     Discord flags:\n\
       --token TOKEN              Discord bot token, default from DISCORD_BOT_TOKEN\n\
       --config PATH              Config file, default shadow.toml or .shadow/config.toml\n\
       --allowed-users IDS        Comma-separated numeric Discord user ids allowed to talk to the bot\n\
       --allow-bots               Allow messages authored by other bots\n\
       --require-mention BOOL     Require @mention in guild channels, default true\n\
       --home-channel ID          Default Discord channel id for proactive delivery\n\
       --home-channel-name NAME   Display name for the home channel\n\
       --session-prefix PREFIX    SQLite session id prefix, default discord\n\n\
     Agent flags accepted here:\n\
       --base-url URL --api-key KEY --model MODEL -C DIR --max-iters N\n\
       --context-chars N --files MODE --commands MODE --yolo --no-read-guard\n"
        .to_string()
}

#[cfg(feature = "discord")]
fn run_discord(args: GatewayArgs) -> Result<(), String> {
    discord_impl::run(args)
}

#[cfg(not(feature = "discord"))]
fn run_discord(_args: GatewayArgs) -> Result<(), String> {
    Err("Discord gateway support is not compiled in; rebuild with `--features discord`".into())
}

#[cfg(feature = "discord")]
mod discord_impl {
    use std::{
        collections::HashSet,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };

    use serenity::{
        all::{ChannelId, GatewayIntents, Message, Ready, UserId},
        async_trait,
        prelude::{Client, Context, EventHandler},
    };

    use crate::db::ShadowDb;

    use super::{GatewayArgs, gateway_workdir, run_agent_once};

    pub fn run(args: GatewayArgs) -> Result<(), String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("failed to start tokio runtime: {e}"))?;
        runtime.block_on(run_async(args))
    }

    async fn run_async(args: GatewayArgs) -> Result<(), String> {
        let token = args.token.clone().unwrap_or_default();
        let intents = GatewayIntents::GUILD_MESSAGES
            | GatewayIntents::DIRECT_MESSAGES
            | GatewayIntents::MESSAGE_CONTENT;
        let handler = Handler {
            args: Arc::new(args),
            busy_sessions: Arc::new(Mutex::new(HashSet::new())),
        };
        let mut client = Client::builder(token, intents)
            .event_handler(handler)
            .await
            .map_err(|e| format!("failed to create Discord client: {e}"))?;
        client
            .start()
            .await
            .map_err(|e| format!("Discord gateway stopped with error: {e}"))
    }

    struct Handler {
        args: Arc<GatewayArgs>,
        busy_sessions: Arc<Mutex<HashSet<String>>>,
    }

    #[async_trait]
    impl EventHandler for Handler {
        async fn ready(&self, _ctx: Context, ready: Ready) {
            eprintln!("shadow gateway discord connected as {}", ready.user.name);
        }

        async fn message(&self, ctx: Context, msg: Message) {
            if msg.author.id == ctx.cache.current_user().id {
                return;
            }
            if msg.author.bot && !self.args.allow_bots {
                return;
            }
            if !self.args.allowed_users.is_empty()
                && !self.args.allowed_users.contains(&msg.author.id.get())
            {
                return;
            }

            let bot_id = ctx.cache.current_user().id;
            let is_dm = msg.guild_id.is_none();
            if !is_dm && self.args.require_mention && !mentions_user(&msg, bot_id) {
                return;
            }

            let prompt = clean_prompt(&msg.content, bot_id);
            let session_id = session_id(&self.args.session_prefix, &msg);
            if let Some(reply) =
                handle_gateway_command(&self.args, &self.busy_sessions, &session_id, &prompt)
            {
                let _ = send_chunks(&ctx, msg.channel_id, &reply).await;
                return;
            }
            if prompt.trim().is_empty() {
                let _ = send_chunks(
                    &ctx,
                    msg.channel_id,
                    "Send a task after the mention, for example: `@Shadow summarize this channel task.`",
                )
                .await;
                return;
            }

            if !mark_busy(&self.busy_sessions, &session_id) {
                let _ = send_chunks(
                    &ctx,
                    msg.channel_id,
                    "That Shadow session is already running. Wait for it to finish, then send the next task.",
                )
                .await;
                return;
            }

            let _ = msg.channel_id.broadcast_typing(&ctx.http).await;
            let args = (*self.args).clone();
            let busy = self.busy_sessions.clone();
            let channel_id = msg.channel_id;
            let http = ctx.http.clone();
            tokio::spawn(async move {
                let typing_active = Arc::new(AtomicBool::new(true));
                let typing_task =
                    tokio::spawn(typing_loop(channel_id, http.clone(), typing_active.clone()));
                let worker_session_id = session_id.clone();
                let response = match tokio::task::spawn_blocking(move || {
                    run_agent_once(args, prompt, worker_session_id)
                })
                .await
                {
                    Ok(response) => response,
                    Err(err) => format!("Shadow worker failed: {err}"),
                };
                typing_active.store(false, Ordering::Relaxed);
                let _ = typing_task.await;
                for chunk in split_discord_message(&response) {
                    let _ = channel_id.say(&http, chunk).await;
                }
                let mut guard = busy.lock().expect("busy session mutex poisoned");
                guard.remove(&session_id);
            });
        }
    }

    fn handle_gateway_command(
        args: &GatewayArgs,
        busy: &Arc<Mutex<HashSet<String>>>,
        session_id: &str,
        prompt: &str,
    ) -> Option<String> {
        let trimmed = prompt.trim();
        if !trimmed.starts_with('/') {
            return None;
        }
        let mut parts = trimmed.split_whitespace();
        let command = parts.next().unwrap_or("").to_ascii_lowercase();
        match command.as_str() {
            "/help" => Some(gateway_command_help()),
            "/status" => Some(session_status(args, busy, session_id)),
            "/sessions" => Some(list_gateway_sessions(args)),
            "/reset" | "/new" => Some(reset_session(args, busy, session_id)),
            _ => Some(format!(
                "Unknown Shadow gateway command `{command}`.\n\n{}",
                gateway_command_help()
            )),
        }
    }

    fn gateway_command_help() -> String {
        "Shadow gateway commands:\n\
         - `/help` show this help\n\
         - `/status` show current session status\n\
         - `/sessions` list recent Discord gateway sessions in this workspace\n\
         - `/reset` or `/new` clear this Discord conversation session"
            .to_string()
    }

    fn session_status(
        args: &GatewayArgs,
        busy: &Arc<Mutex<HashSet<String>>>,
        session_id: &str,
    ) -> String {
        let running = busy
            .lock()
            .map(|guard| guard.contains(session_id))
            .unwrap_or(false);
        match gateway_workdir(args).and_then(|dir| {
            let db = ShadowDb::open(&dir)?;
            let exists = db.has_session(session_id)?;
            let summary = db.session_summary(session_id)?;
            Ok((dir, exists, summary))
        }) {
            Ok((dir, exists, summary)) => {
                let mut out = format!(
                    "Shadow session `{session_id}`\n- running: {}\n- saved: {}\n- workdir: {}",
                    running,
                    exists,
                    dir.display()
                );
                if let Some(home) = args.home_channel.as_ref() {
                    out.push_str("\n- home_channel: ");
                    out.push_str(home);
                    if let Some(name) = args.home_channel_name.as_ref() {
                        out.push_str(" (");
                        out.push_str(name);
                        out.push(')');
                    }
                }
                if let Some(summary) = summary.filter(|s| !s.trim().is_empty()) {
                    out.push_str("\n- summary: ");
                    out.push_str(&summary.chars().take(500).collect::<String>());
                }
                out
            }
            Err(err) => format!("Shadow status error: {err}"),
        }
    }

    fn list_gateway_sessions(args: &GatewayArgs) -> String {
        match gateway_workdir(args).and_then(|dir| {
            let db = ShadowDb::open(&dir)?;
            let sessions = db.list_sessions(100)?;
            Ok(sessions)
        }) {
            Ok(sessions) => {
                let mut lines = sessions
                    .into_iter()
                    .filter(|session| session.id.starts_with(&args.session_prefix))
                    .take(10)
                    .map(|session| {
                        format!(
                            "- `{}` [{}] {}",
                            session.id,
                            session.outcome,
                            trim_one_line(&session.task, 90)
                        )
                    })
                    .collect::<Vec<_>>();
                if lines.is_empty() {
                    "No saved Shadow Discord sessions in this workspace.".into()
                } else {
                    lines.insert(0, "Recent Shadow Discord sessions:".into());
                    lines.join("\n")
                }
            }
            Err(err) => format!("Shadow sessions error: {err}"),
        }
    }

    fn reset_session(
        args: &GatewayArgs,
        busy: &Arc<Mutex<HashSet<String>>>,
        session_id: &str,
    ) -> String {
        let running = busy
            .lock()
            .map(|guard| guard.contains(session_id))
            .unwrap_or(false);
        if running {
            return "This Shadow session is currently running. Wait for it to finish before reset."
                .into();
        }
        match gateway_workdir(args).and_then(|dir| {
            let db = ShadowDb::open(&dir)?;
            db.delete_session(session_id)
        }) {
            Ok(true) => format!("Reset Shadow session `{session_id}`."),
            Ok(false) => format!("No saved Shadow session existed for `{session_id}`."),
            Err(err) => format!("Shadow reset error: {err}"),
        }
    }

    async fn typing_loop(
        channel_id: ChannelId,
        http: Arc<serenity::http::Http>,
        active: Arc<AtomicBool>,
    ) {
        while active.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_secs(8)).await;
            if active.load(Ordering::Relaxed) {
                let _ = channel_id.broadcast_typing(&http).await;
            }
        }
    }

    fn mentions_user(msg: &Message, user_id: UserId) -> bool {
        msg.mentions.iter().any(|user| user.id == user_id)
    }

    fn clean_prompt(content: &str, bot_id: UserId) -> String {
        let id = bot_id.get();
        content
            .replace(&format!("<@{id}>"), "")
            .replace(&format!("<@!{id}>"), "")
            .trim()
            .to_string()
    }

    fn session_id(prefix: &str, msg: &Message) -> String {
        if msg.guild_id.is_none() {
            format!("{prefix}-dm-{}", msg.author.id.get())
        } else {
            format!("{prefix}-ch-{}", msg.channel_id.get())
        }
    }

    fn mark_busy(busy: &Arc<Mutex<HashSet<String>>>, session_id: &str) -> bool {
        let mut guard = busy.lock().expect("busy session mutex poisoned");
        guard.insert(session_id.to_string())
    }

    async fn send_chunks(ctx: &Context, channel_id: ChannelId, text: &str) -> serenity::Result<()> {
        for chunk in split_discord_message(text) {
            channel_id.say(&ctx.http, chunk).await?;
        }
        Ok(())
    }

    fn split_discord_message(text: &str) -> Vec<String> {
        const LIMIT: usize = 1900;
        if text.trim().is_empty() {
            return vec!["(empty response)".into()];
        }
        let mut chunks = Vec::new();
        let mut current = String::new();
        for line in text.lines() {
            let addition = if current.is_empty() {
                line.len()
            } else {
                line.len() + 1
            };
            if current.len() + addition > LIMIT && !current.is_empty() {
                chunks.push(current);
                current = String::new();
            }
            if line.len() > LIMIT {
                for part in split_long_line(line, LIMIT) {
                    if !current.is_empty() {
                        chunks.push(current);
                        current = String::new();
                    }
                    chunks.push(part);
                }
                continue;
            }
            if !current.is_empty() {
                current.push('\n');
            }
            current.push_str(line);
        }
        if !current.is_empty() {
            chunks.push(current);
        }
        chunks
    }

    fn split_long_line(line: &str, limit: usize) -> Vec<String> {
        let mut out = Vec::new();
        let mut current = String::new();
        for ch in line.chars() {
            if current.len() + ch.len_utf8() > limit && !current.is_empty() {
                out.push(current);
                current = String::new();
            }
            current.push(ch);
        }
        if !current.is_empty() {
            out.push(current);
        }
        out
    }

    fn trim_one_line(text: &str, limit: usize) -> String {
        let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if one_line.chars().count() <= limit {
            one_line
        } else {
            format!("{}...", one_line.chars().take(limit).collect::<String>())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_discord_gateway_args() {
        let args = GatewayArgs::parse(vec![
            "discord".into(),
            "--token".into(),
            "tok".into(),
            "--allowed-users".into(),
            "<@123>,user:456".into(),
            "--require-mention".into(),
            "false".into(),
            "--model".into(),
            "m".into(),
        ])
        .unwrap();
        assert_eq!(args.platform, "discord");
        assert_eq!(args.token.as_deref(), Some("tok"));
        assert!(args.allowed_users.contains(&123));
        assert!(args.allowed_users.contains(&456));
        assert!(!args.require_mention);
        assert_eq!(args.agent_args.model.as_deref(), Some("m"));
    }

    #[test]
    fn parses_discord_gateway_config_file() {
        let dir =
            std::env::temp_dir().join(format!("shadow-gateway-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shadow.toml");
        std::fs::write(
            &path,
            r#"
            [model]
            base_url = "http://localhost:1234/v1"
            model = "configured-model"

            [gateway]
            session_prefix = "cfg"

            [gateway.discord]
            token = "configured-token"
            home_channel = "789"
            home_channel_name = "updates"
            allowed_users = ["123"]
            allow_bots = true
            require_mention = false
            "#,
        )
        .unwrap();
        let args = GatewayArgs::parse(vec![
            "discord".into(),
            "--config".into(),
            path.display().to_string(),
            "--token".into(),
            "configured-token".into(),
            "--session-prefix".into(),
            "cfg".into(),
            "--allowed-users".into(),
            "123".into(),
            "--allow-bots".into(),
            "--require-mention".into(),
            "false".into(),
            "--home-channel".into(),
            "789".into(),
            "--home-channel-name".into(),
            "updates".into(),
        ])
        .unwrap();
        assert_eq!(args.token.as_deref(), Some("configured-token"));
        assert_eq!(args.session_prefix, "cfg");
        assert!(args.allowed_users.contains(&123));
        assert_eq!(args.home_channel.as_deref(), Some("789"));
        assert_eq!(args.home_channel_name.as_deref(), Some("updates"));
        assert!(args.allow_bots);
        assert!(!args.require_mention);
        assert_eq!(
            args.agent_args.config.as_deref(),
            Some(path.to_str().unwrap())
        );
        std::fs::remove_dir_all(dir).ok();
    }
}
