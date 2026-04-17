use shadow_agent::{agent::Agent, cli::Args, config::Config, tools};

fn main() {
    if let Err(err) = run() {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args = Args::parse(std::env::args().skip(1).collect())?;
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
    let config = Config::load(args)?;
    let mut agent = Agent::new(config)?;
    let answer = agent.run()?;
    if !answer.trim().is_empty() {
        println!("{answer}");
    }
    Ok(())
}
