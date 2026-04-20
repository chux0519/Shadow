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
    pub http_proxy: Option<String>,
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
        let network_config = file_config.network.as_ref();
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
        let mut http_proxy = env_or_file("SHADOW_HTTP_PROXY", &env_file)
            .or_else(|| env_or_file("SHADOW_PROXY", &env_file))
            .or_else(|| {
                network_config
                    .and_then(|cfg| cfg.proxy_env.as_deref())
                    .and_then(|key| env_or_file(key, &env_file).or_else(|| env::var(key).ok()))
            })
            .or_else(|| network_config.and_then(|cfg| cfg.proxy.clone()));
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
                "--http-proxy" | "--proxy" => {
                    i += 1;
                    http_proxy = Some(required(&rest, i, "--http-proxy")?);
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
        http_proxy = http_proxy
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
            http_proxy,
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
       --http-proxy URL           Global HTTP CONNECT proxy for gateway traffic\n\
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
        error::Error,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };

    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use serenity::{
        all::{ChannelId, GatewayIntents, Message, Ready, UserId},
        async_trait,
        http::HttpBuilder,
        prelude::{Context, EventHandler},
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
    };
    use tokio_tungstenite::{
        client_async_tls_with_config, connect_async_tls_with_config,
        tungstenite::Message as WsMessage,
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
        eprintln!(
            "shadow gateway discord starting: require_mention={}, allowed_users={}, home_channel={}, proxy={}",
            args.require_mention,
            args.allowed_users.len(),
            args.home_channel.as_deref().unwrap_or("<unset>"),
            args.http_proxy.as_deref().unwrap_or("<unset>")
        );
        let args = Arc::new(args);
        let busy_sessions = Arc::new(Mutex::new(HashSet::new()));
        let thread_channels = Arc::new(Mutex::new(HashSet::new()));
        if args.http_proxy.is_some() {
            return run_proxy_gateway(args, busy_sessions, thread_channels).await;
        }
        loop {
            let token = args.token.clone().unwrap_or_default();
            let intents = GatewayIntents::GUILD_MESSAGES
                | GatewayIntents::DIRECT_MESSAGES
                | GatewayIntents::MESSAGE_CONTENT;
            let handler = Handler {
                args: args.clone(),
                busy_sessions: busy_sessions.clone(),
            };
            let http = discord_http(token, args.http_proxy.as_deref())?;
            let mut client = serenity::client::ClientBuilder::new_with_http(http, intents)
                .event_handler(handler)
                .await
                .map_err(|e| format!("failed to create Discord client: {e}"))?;
            match client.start().await {
                Ok(()) => eprintln!("shadow gateway discord client stopped; reconnecting in 5s"),
                Err(err) => {
                    eprintln!("shadow gateway discord client error: {err}; reconnecting in 5s")
                }
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }

    fn discord_http(
        token: String,
        proxy_url: Option<&str>,
    ) -> Result<serenity::http::Http, String> {
        let mut http = HttpBuilder::new(token);
        if let Some(proxy_url) = proxy_url {
            let proxy = reqwest::Proxy::all(proxy_url)
                .map_err(|e| format!("invalid Discord HTTP proxy {proxy_url:?}: {e}"))?;
            let client = reqwest::Client::builder()
                .proxy(proxy)
                .build()
                .map_err(|e| format!("failed to build proxied Discord HTTP client: {e}"))?;
            http = http.client(client);
            eprintln!("shadow gateway discord HTTP proxy enabled: {proxy_url}");
        }
        Ok(http.build())
    }

    async fn run_proxy_gateway(
        args: Arc<GatewayArgs>,
        busy_sessions: Arc<Mutex<HashSet<String>>>,
        thread_channels: Arc<Mutex<HashSet<u64>>>,
    ) -> Result<(), String> {
        let token = args.token.clone().unwrap_or_default();
        let http = proxied_reqwest(args.http_proxy.as_deref())?;
        loop {
            match proxy_gateway_once(
                args.clone(),
                busy_sessions.clone(),
                thread_channels.clone(),
                http.clone(),
                token.clone(),
            )
            .await
            {
                Ok(()) => {
                    eprintln!("shadow gateway discord proxy gateway stopped; reconnecting in 5s")
                }
                Err(err) => {
                    eprintln!(
                        "shadow gateway discord proxy gateway error: {err}; reconnecting in 5s"
                    )
                }
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }

    fn proxied_reqwest(proxy_url: Option<&str>) -> Result<reqwest::Client, String> {
        let mut builder = reqwest::Client::builder();
        if let Some(proxy_url) = proxy_url {
            let proxy = reqwest::Proxy::all(proxy_url)
                .map_err(|e| format!("invalid HTTP proxy {proxy_url:?}: {e}"))?;
            builder = builder.proxy(proxy);
        }
        builder
            .build()
            .map_err(|e| format!("failed to build HTTP client: {e}"))
    }

    async fn proxy_gateway_once(
        args: Arc<GatewayArgs>,
        busy_sessions: Arc<Mutex<HashSet<String>>>,
        thread_channels: Arc<Mutex<HashSet<u64>>>,
        http: reqwest::Client,
        token: String,
    ) -> Result<(), String> {
        let (mut ws, _) = connect_gateway_ws(args.http_proxy.as_deref()).await?;
        let hello = ws
            .next()
            .await
            .ok_or_else(|| "Discord gateway closed before hello".to_string())?
            .map_err(|e| format!("Discord gateway hello failed: {e}"))?;
        let hello = ws_json(hello)?;
        let heartbeat_ms = hello
            .get("d")
            .and_then(|d| d.get("heartbeat_interval"))
            .and_then(Value::as_u64)
            .unwrap_or(45_000);
        ws.send(WsMessage::Text(
            json!({
                "op": 2,
                "d": {
                    "token": bot_token_raw(&token),
                    "intents": 33280,
                    "properties": {
                        "os": std::env::consts::OS,
                        "browser": "shadow-agent",
                        "device": "shadow-agent"
                    }
                }
            })
            .to_string(),
        ))
        .await
        .map_err(|e| format!("failed to identify Discord gateway: {e}"))?;

        let mut seq: Option<i64> = None;
        let mut bot_id: Option<u64> = None;
        let mut heartbeat = tokio::time::interval(Duration::from_millis(heartbeat_ms));
        loop {
            tokio::select! {
                _ = heartbeat.tick() => {
                    ws.send(WsMessage::Text(json!({"op": 1, "d": seq}).to_string()))
                        .await
                        .map_err(|e| format!("failed to heartbeat Discord gateway: {e}"))?;
                }
                item = ws.next() => {
                    let Some(item) = item else { return Err("Discord gateway websocket closed".into()); };
                    let value = ws_json(item.map_err(|e| format!("Discord gateway read failed: {e}"))?)?;
                    if let Some(s) = value.get("s").and_then(Value::as_i64) {
                        seq = Some(s);
                    }
                    match value.get("op").and_then(Value::as_i64).unwrap_or(-1) {
                        0 => {
                            match value.get("t").and_then(Value::as_str).unwrap_or("") {
                                "READY" => {
                                    bot_id = value.pointer("/d/user/id").and_then(Value::as_str).and_then(|id| id.parse().ok());
                                    let name = value.pointer("/d/user/username").and_then(Value::as_str).unwrap_or("Shadow");
                                    eprintln!("shadow gateway discord connected as {name}");
                                }
                                "MESSAGE_CREATE" => {
                                    if let (Some(bot_id), Some(msg)) = (bot_id, SimpleMessage::from_value(value.get("d").unwrap_or(&Value::Null))) {
                                        handle_simple_message(args.clone(), busy_sessions.clone(), thread_channels.clone(), http.clone(), token.clone(), bot_id, msg).await;
                                    }
                                }
                                _ => {}
                            }
                        }
                        1 => {
                            ws.send(WsMessage::Text(json!({"op": 1, "d": seq}).to_string()))
                                .await
                                .map_err(|e| format!("failed to heartbeat Discord gateway: {e}"))?;
                        }
                        7 => return Err("Discord requested reconnect".into()),
                        9 => return Err("Discord invalid session".into()),
                        _ => {}
                    }
                }
            }
        }
    }

    async fn connect_gateway_ws(
        proxy_url: Option<&str>,
    ) -> Result<
        (
            tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>,
            tokio_tungstenite::tungstenite::handshake::client::Response,
        ),
        String,
    > {
        let gateway = "wss://gateway.discord.gg/?v=10&encoding=json";
        if let Some(proxy_url) = proxy_url {
            let stream = http_connect(proxy_url, "gateway.discord.gg", 443).await?;
            return client_async_tls_with_config(gateway, stream, None, None)
                .await
                .map_err(|e| format!("failed to connect Discord gateway through proxy: {e}"));
        }
        connect_async_tls_with_config(gateway, None, false, None)
            .await
            .map_err(|e| format!("failed to connect Discord gateway: {e}"))
    }

    async fn http_connect(proxy_url: &str, host: &str, port: u16) -> Result<TcpStream, String> {
        let proxy = reqwest::Url::parse(proxy_url)
            .map_err(|e| format!("invalid proxy URL {proxy_url:?}: {e}"))?;
        if proxy.scheme() != "http" {
            return Err(format!(
                "only http:// proxies are supported for Discord gateway, got {proxy_url:?}"
            ));
        }
        let proxy_host = proxy
            .host_str()
            .ok_or_else(|| format!("proxy URL missing host: {proxy_url:?}"))?;
        let proxy_port = proxy.port_or_known_default().unwrap_or(8080);
        let mut stream = TcpStream::connect((proxy_host, proxy_port))
            .await
            .map_err(|e| format!("failed to connect proxy {proxy_host}:{proxy_port}: {e}"))?;
        let request = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n");
        stream
            .write_all(request.as_bytes())
            .await
            .map_err(|e| format!("failed to write proxy CONNECT request: {e}"))?;
        let mut buf = Vec::new();
        let mut byte = [0_u8; 1];
        while !buf.ends_with(b"\r\n\r\n") && buf.len() < 8192 {
            let n = stream
                .read(&mut byte)
                .await
                .map_err(|e| format!("failed to read proxy CONNECT response: {e}"))?;
            if n == 0 {
                break;
            }
            buf.push(byte[0]);
        }
        let response = String::from_utf8_lossy(&buf);
        if !response.starts_with("HTTP/1.1 200") && !response.starts_with("HTTP/1.0 200") {
            return Err(format!(
                "proxy CONNECT failed: {}",
                response.lines().next().unwrap_or("<empty response>")
            ));
        }
        Ok(stream)
    }

    fn ws_json(message: WsMessage) -> Result<Value, String> {
        match message {
            WsMessage::Text(text) => serde_json::from_str(&text)
                .map_err(|e| format!("failed to parse Discord gateway JSON: {e}")),
            WsMessage::Binary(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| format!("failed to parse Discord gateway JSON: {e}")),
            WsMessage::Close(frame) => Err(format!("Discord gateway closed: {frame:?}")),
            other => Err(format!("unexpected Discord gateway message: {other:?}")),
        }
    }

    #[derive(Debug, Clone)]
    struct SimpleMessage {
        id: u64,
        author_id: u64,
        author_bot: bool,
        channel_id: u64,
        guild_id: Option<u64>,
        content: String,
        mentions: Vec<u64>,
    }

    impl SimpleMessage {
        fn from_value(value: &Value) -> Option<Self> {
            Some(Self {
                id: value.get("id")?.as_str()?.parse().ok()?,
                author_id: value.pointer("/author/id")?.as_str()?.parse().ok()?,
                author_bot: value
                    .pointer("/author/bot")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                channel_id: value.get("channel_id")?.as_str()?.parse().ok()?,
                guild_id: value
                    .get("guild_id")
                    .and_then(Value::as_str)
                    .and_then(|id| id.parse().ok()),
                content: value
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                mentions: value
                    .get("mentions")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| {
                                item.get("id")
                                    .and_then(Value::as_str)
                                    .and_then(|id| id.parse().ok())
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            })
        }
    }

    async fn handle_simple_message(
        args: Arc<GatewayArgs>,
        busy: Arc<Mutex<HashSet<String>>>,
        thread_channels: Arc<Mutex<HashSet<u64>>>,
        http: reqwest::Client,
        token: String,
        bot_id: u64,
        msg: SimpleMessage,
    ) {
        eprintln!(
            "shadow gateway discord received message: author={}, bot={}, channel={}, guild={}",
            msg.author_id,
            msg.author_bot,
            msg.channel_id,
            msg.guild_id
                .map(|id| id.to_string())
                .unwrap_or_else(|| "<dm>".to_string())
        );
        if msg.author_id == bot_id {
            return;
        }
        if msg.author_bot && !args.allow_bots {
            eprintln!(
                "shadow gateway discord ignored bot message: author={}, channel={}",
                msg.author_id, msg.channel_id
            );
            return;
        }
        if !args.allowed_users.is_empty() && !args.allowed_users.contains(&msg.author_id) {
            eprintln!(
                "shadow gateway discord ignored unauthorized user: author={}, channel={}",
                msg.author_id, msg.channel_id
            );
            return;
        }
        let is_dm = msg.guild_id.is_none();
        let home_channel = args
            .home_channel
            .as_deref()
            .and_then(|value| value.parse::<u64>().ok())
            .is_some_and(|id| id == msg.channel_id);
        let session_id = if is_dm {
            format!("{}-dm-{}", args.session_prefix, msg.author_id)
        } else {
            format!("{}-ch-{}", args.session_prefix, msg.channel_id)
        };
        let known_thread = is_known_thread(&args, &thread_channels, msg.channel_id, &session_id);
        if !is_dm
            && args.require_mention
            && !home_channel
            && !known_thread
            && !msg.mentions.contains(&bot_id)
        {
            eprintln!(
                "shadow gateway discord ignored unmentioned guild message: author={}, channel={}",
                msg.author_id, msg.channel_id
            );
            return;
        }

        let prompt = clean_prompt_text(&msg.content, bot_id);
        let target_channel = if home_channel && !is_dm {
            match create_thread_from_message(
                &http,
                &token,
                msg.channel_id,
                msg.id,
                &thread_name_from_prompt(&prompt),
            )
            .await
            {
                Ok(thread_id) => {
                    if let Ok(mut guard) = thread_channels.lock() {
                        guard.insert(thread_id);
                    }
                    thread_id
                }
                Err(err) => {
                    eprintln!("shadow gateway discord create thread failed: {err}");
                    msg.channel_id
                }
            }
        } else {
            msg.channel_id
        };
        let session_id = if is_dm {
            session_id
        } else {
            format!("{}-ch-{}", args.session_prefix, target_channel)
        };
        eprintln!(
            "shadow gateway discord accepted message: author={}, channel={}, session={}",
            msg.author_id, target_channel, session_id
        );
        if prompt.trim().eq_ignore_ascii_case("/summarize")
            || prompt.trim().eq_ignore_ascii_case("/summary")
            || prompt.trim().eq_ignore_ascii_case("/title")
        {
            let reply =
                summarize_and_rename_thread(&args, &http, &token, target_channel, &session_id)
                    .await;
            if let Err(err) = send_chunks_http(&http, &token, target_channel, &reply).await {
                eprintln!("shadow gateway discord send failed: {err}");
            }
            return;
        }
        if let Some(reply) = handle_gateway_command(&args, &busy, &session_id, &prompt) {
            if let Err(err) = send_chunks_http(&http, &token, target_channel, &reply).await {
                eprintln!("shadow gateway discord send failed: {err}");
            }
            return;
        }
        if prompt.trim().is_empty() {
            if let Err(err) = send_chunks_http(
                &http,
                &token,
                target_channel,
                "Send a task after the mention, for example: `@Shadow summarize this channel task.`",
            ).await {
                eprintln!("shadow gateway discord send failed: {err}");
            }
            return;
        }
        if !mark_busy(&busy, &session_id) {
            if let Err(err) = send_chunks_http(
                &http,
                &token,
                target_channel,
                "That Shadow session is already running. Wait for it to finish, then send the next task.",
            ).await {
                eprintln!("shadow gateway discord send failed: {err}");
            }
            return;
        }
        let _ = typing_http(&http, &token, target_channel).await;
        let args_for_worker = (*args).clone();
        let busy_for_worker = busy.clone();
        tokio::spawn(async move {
            let worker_session_id = session_id.clone();
            let response = match tokio::task::spawn_blocking(move || {
                run_agent_once(args_for_worker, prompt, worker_session_id)
            })
            .await
            {
                Ok(response) => response,
                Err(err) => format!("Shadow worker failed: {err}"),
            };
            if let Err(err) = send_chunks_http(&http, &token, target_channel, &response).await {
                eprintln!("shadow gateway discord send failed: {err}");
            }
            let mut guard = busy_for_worker.lock().expect("busy session mutex poisoned");
            guard.remove(&session_id);
        });
    }

    async fn send_chunks_http(
        http: &reqwest::Client,
        token: &str,
        channel_id: u64,
        text: &str,
    ) -> Result<(), String> {
        for chunk in split_discord_message(text) {
            let url = format!("https://discord.com/api/v10/channels/{channel_id}/messages");
            let response = http
                .post(url)
                .header("authorization", bot_auth(token))
                .header("user-agent", "shadow-agent")
                .json(&json!({ "content": chunk }))
                .send()
                .await
                .map_err(|e| format!("Discord HTTP request failed: {e}"))?;
            if !response.status().is_success() {
                let status = response.status();
                let body = response.text().await.unwrap_or_default();
                return Err(format!(
                    "Discord send failed: {status}: {}",
                    trim_one_line(&body, 500)
                ));
            }
        }
        Ok(())
    }

    async fn create_thread_from_message(
        http: &reqwest::Client,
        token: &str,
        channel_id: u64,
        message_id: u64,
        name: &str,
    ) -> Result<u64, String> {
        let url = format!(
            "https://discord.com/api/v10/channels/{channel_id}/messages/{message_id}/threads"
        );
        let response = http
            .post(url)
            .header("authorization", bot_auth(token))
            .header("user-agent", "shadow-agent")
            .json(&json!({
                "name": sanitize_thread_name(name),
                "auto_archive_duration": 1440
            }))
            .send()
            .await
            .map_err(|e| format!("Discord create thread request failed: {e}"))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|e| format!("failed to read create thread response: {e}"))?;
        if !status.is_success() {
            return Err(format!(
                "Discord create thread failed: {status}: {}",
                trim_one_line(&body, 500)
            ));
        }
        serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|value| {
                value
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|id| id.parse().ok())
            })
            .ok_or_else(|| {
                format!(
                    "Discord create thread response missing id: {}",
                    trim_one_line(&body, 500)
                )
            })
    }

    async fn edit_channel_name(
        http: &reqwest::Client,
        token: &str,
        channel_id: u64,
        name: &str,
    ) -> Result<(), String> {
        let url = format!("https://discord.com/api/v10/channels/{channel_id}");
        let response = http
            .patch(url)
            .header("authorization", bot_auth(token))
            .header("user-agent", "shadow-agent")
            .json(&json!({ "name": sanitize_thread_name(name) }))
            .send()
            .await
            .map_err(|e| format!("Discord edit channel request failed: {e}"))?;
        if response.status().is_success() {
            return Ok(());
        }
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        Err(format!(
            "Discord edit channel failed: {status}: {}",
            trim_one_line(&body, 500)
        ))
    }

    async fn fetch_channel_messages(
        http: &reqwest::Client,
        token: &str,
        channel_id: u64,
        limit: usize,
    ) -> Result<Vec<SimpleMessage>, String> {
        let url = format!(
            "https://discord.com/api/v10/channels/{channel_id}/messages?limit={}",
            limit.min(100)
        );
        let response = http
            .get(url)
            .header("authorization", bot_auth(token))
            .header("user-agent", "shadow-agent")
            .send()
            .await
            .map_err(|e| format!("Discord fetch messages request failed: {e}"))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|e| format!("failed to read fetch messages response: {e}"))?;
        if !status.is_success() {
            return Err(format!(
                "Discord fetch messages failed: {status}: {}",
                trim_one_line(&body, 500)
            ));
        }
        let mut messages = serde_json::from_str::<Vec<Value>>(&body)
            .map_err(|e| format!("failed to parse Discord messages JSON: {e}"))?
            .into_iter()
            .filter_map(|value| SimpleMessage::from_value(&value))
            .collect::<Vec<_>>();
        messages.reverse();
        Ok(messages)
    }

    async fn summarize_and_rename_thread(
        args: &GatewayArgs,
        http: &reqwest::Client,
        token: &str,
        channel_id: u64,
        session_id: &str,
    ) -> String {
        if args
            .home_channel
            .as_deref()
            .and_then(|value| value.parse::<u64>().ok())
            .is_some_and(|home| home == channel_id)
        {
            return "Run `/summarize` inside a Shadow thread.".into();
        }
        let messages = match fetch_channel_messages(http, token, channel_id, 80).await {
            Ok(messages) => messages,
            Err(err) => return format!("Shadow thread summary error: {err}"),
        };
        let transcript = messages
            .iter()
            .filter(|msg| !msg.content.trim().is_empty())
            .map(|msg| {
                format!(
                    "{}: {}",
                    if msg.author_bot { "Shadow" } else { "User" },
                    trim_one_line(&msg.content, 1200)
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        if transcript.trim().is_empty() {
            return "No readable messages found in this thread.".into();
        }
        let task = format!(
            "Summarize this Discord thread and propose a concise thread title. \
             Return exactly JSON with keys title and summary. Keep title under 80 characters.\n\n{transcript}"
        );
        let raw = run_agent_once(args.clone(), task, format!("{session_id}-thread-summary"));
        let (title, summary) = parse_title_summary(&raw).unwrap_or_else(|| {
            (
                thread_name_from_prompt(&transcript),
                trim_one_line(&raw, 1800),
            )
        });
        let rename = edit_channel_name(http, token, channel_id, &title).await;
        match rename {
            Ok(()) => format!(
                "Thread renamed to `{}`.\n\n{}",
                sanitize_thread_name(&title),
                summary
            ),
            Err(err) => format!(
                "Thread summary generated, but rename failed: {err}\n\nSuggested title: `{}`\n\n{}",
                sanitize_thread_name(&title),
                summary
            ),
        }
    }

    fn parse_title_summary(raw: &str) -> Option<(String, String)> {
        let text = raw.trim();
        let json_text = text
            .strip_prefix("```json")
            .or_else(|| text.strip_prefix("```"))
            .and_then(|body| body.strip_suffix("```"))
            .map(str::trim)
            .unwrap_or(text);
        let value = serde_json::from_str::<Value>(json_text).ok()?;
        let title = value.get("title")?.as_str()?.trim().to_string();
        let summary = value.get("summary")?.as_str()?.trim().to_string();
        if title.is_empty() || summary.is_empty() {
            None
        } else {
            Some((title, summary))
        }
    }

    fn is_known_thread(
        args: &GatewayArgs,
        thread_channels: &Arc<Mutex<HashSet<u64>>>,
        channel_id: u64,
        session_id: &str,
    ) -> bool {
        if thread_channels
            .lock()
            .map(|guard| guard.contains(&channel_id))
            .unwrap_or(false)
        {
            return true;
        }
        gateway_workdir(args)
            .and_then(|dir| ShadowDb::open(&dir))
            .and_then(|db| db.has_session(session_id))
            .unwrap_or(false)
    }

    fn thread_name_from_prompt(prompt: &str) -> String {
        let mut title = clean_thread_title(prompt);
        if title.is_empty() {
            title = "Shadow task".into();
        }
        sanitize_thread_name(&title)
    }

    fn clean_thread_title(text: &str) -> String {
        text.lines()
            .next()
            .unwrap_or("")
            .trim()
            .trim_start_matches('/')
            .chars()
            .filter(|ch| !ch.is_control())
            .collect::<String>()
    }

    fn sanitize_thread_name(name: &str) -> String {
        let mut out = trim_one_line(name, 80)
            .chars()
            .filter(|ch| !ch.is_control())
            .collect::<String>()
            .trim()
            .to_string();
        if out.is_empty() {
            out = "Shadow task".into();
        }
        out
    }

    async fn typing_http(
        http: &reqwest::Client,
        token: &str,
        channel_id: u64,
    ) -> Result<(), String> {
        let url = format!("https://discord.com/api/v10/channels/{channel_id}/typing");
        let response = http
            .post(url)
            .header("authorization", bot_auth(token))
            .header("user-agent", "shadow-agent")
            .send()
            .await
            .map_err(|e| format!("Discord typing request failed: {e}"))?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(format!("Discord typing failed: {}", response.status()))
        }
    }

    fn bot_auth(token: &str) -> String {
        let token = token.trim();
        if token.starts_with("Bot ") || token.starts_with("Bearer ") {
            token.to_string()
        } else {
            format!("Bot {token}")
        }
    }

    fn bot_token_raw(token: &str) -> &str {
        token
            .trim()
            .strip_prefix("Bot ")
            .or_else(|| token.trim().strip_prefix("Bearer "))
            .unwrap_or_else(|| token.trim())
    }

    fn clean_prompt_text(content: &str, bot_id: u64) -> String {
        content
            .replace(&format!("<@{bot_id}>"), "")
            .replace(&format!("<@!{bot_id}>"), "")
            .trim()
            .to_string()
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
            eprintln!(
                "shadow gateway discord received message: author={}, bot={}, channel={}, guild={}",
                msg.author.id.get(),
                msg.author.bot,
                msg.channel_id.get(),
                msg.guild_id
                    .map(|id| id.get().to_string())
                    .unwrap_or_else(|| "<dm>".to_string())
            );
            if msg.author.id == ctx.cache.current_user().id {
                return;
            }
            if msg.author.bot && !self.args.allow_bots {
                eprintln!(
                    "shadow gateway discord ignored bot message: author={}, channel={}",
                    msg.author.id.get(),
                    msg.channel_id.get()
                );
                return;
            }
            if !self.args.allowed_users.is_empty()
                && !self.args.allowed_users.contains(&msg.author.id.get())
            {
                eprintln!(
                    "shadow gateway discord ignored unauthorized user: author={}, channel={}",
                    msg.author.id.get(),
                    msg.channel_id.get()
                );
                return;
            }

            let bot_id = ctx.cache.current_user().id;
            let is_dm = msg.guild_id.is_none();
            let home_channel = is_home_channel(&self.args, msg.channel_id);
            if !is_dm && self.args.require_mention && !home_channel && !mentions_user(&msg, bot_id)
            {
                eprintln!(
                    "shadow gateway discord ignored unmentioned guild message: author={}, channel={}",
                    msg.author.id.get(),
                    msg.channel_id.get()
                );
                return;
            }

            let prompt = clean_prompt(&msg.content, bot_id);
            let session_id = session_id(&self.args.session_prefix, &msg);
            eprintln!(
                "shadow gateway discord accepted message: author={}, channel={}, session={}",
                msg.author.id.get(),
                msg.channel_id.get(),
                session_id
            );
            if let Some(reply) =
                handle_gateway_command(&self.args, &self.busy_sessions, &session_id, &prompt)
            {
                if let Err(err) = send_chunks(&ctx, msg.channel_id, &reply).await {
                    eprintln!(
                        "shadow gateway discord send failed: {}",
                        format_error_chain(&err)
                    );
                }
                return;
            }
            if prompt.trim().is_empty() {
                if let Err(err) = send_chunks(
                    &ctx,
                    msg.channel_id,
                    "Send a task after the mention, for example: `@Shadow summarize this channel task.`",
                )
                .await
                {
                    eprintln!(
                        "shadow gateway discord send failed: {}",
                        format_error_chain(&err)
                    );
                }
                return;
            }

            if !mark_busy(&self.busy_sessions, &session_id) {
                if let Err(err) = send_chunks(
                    &ctx,
                    msg.channel_id,
                    "That Shadow session is already running. Wait for it to finish, then send the next task.",
                )
                .await
                {
                    eprintln!(
                        "shadow gateway discord send failed: {}",
                        format_error_chain(&err)
                    );
                }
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
                    if let Err(err) = channel_id.say(&http, chunk).await {
                        eprintln!(
                            "shadow gateway discord send failed: {}",
                            format_error_chain(&err)
                        );
                    }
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
            "/summarize" | "/summary" | "/title" => Some(
                "Run `/summarize` inside a Shadow thread to summarize it and rename the thread."
                    .into(),
            ),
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
         - `/summarize` summarize this Shadow thread and rename it\n\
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

    fn is_home_channel(args: &GatewayArgs, channel_id: ChannelId) -> bool {
        args.home_channel
            .as_deref()
            .and_then(|value| value.parse::<u64>().ok())
            .is_some_and(|id| id == channel_id.get())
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

    fn format_error_chain(err: &(dyn Error + 'static)) -> String {
        let mut parts = vec![format!("{err}")];
        let mut source = err.source();
        while let Some(err) = source {
            parts.push(format!("{err}"));
            source = err.source();
        }
        parts.join(" | caused by: ")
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
