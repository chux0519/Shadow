use std::path::PathBuf;

use shadow_agent::{agent::Agent, cli::Args, config::Config, db::ShadowDb, gateway, tools};

fn main() {
    if let Err(err) = run() {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let argv = std::env::args().skip(1).collect::<Vec<_>>();
    if argv.first().map(String::as_str) == Some("gateway") {
        return gateway::run(argv.into_iter().skip(1).collect());
    }
    let args = Args::parse(argv)?;
    if args.version {
        println!("shadow-agent {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.list_tools {
        let schemas = tools::tool_schemas();
        println!(
            "{}",
            serde_json::to_string_pretty(&schemas)
                .map_err(|e| format!("failed to encode tool schemas: {e}"))?
        );
        return Ok(());
    }
    if args.list_sessions {
        let workdir = resolve_workdir(args.workdir.as_deref())?;
        let db = ShadowDb::open(&workdir)?;
        for session in db.list_sessions(50)? {
            println!(
                "{}\t{}\t{}\t{}\t{}",
                session.id, session.updated_ms, session.outcome, session.model, session.task
            );
        }
        return Ok(());
    }
    let config = Config::load(args)?;
    let mut agent = Agent::new(config)?;
    let answer = agent.run()?;
    if !answer.trim().is_empty() {
        println!("{answer}");
    }
    Ok(())
}

fn resolve_workdir(raw: Option<&str>) -> Result<PathBuf, String> {
    let path = raw
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    path.canonicalize()
        .map_err(|e| format!("failed to resolve workdir: {e}"))
}
