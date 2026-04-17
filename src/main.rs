use shadow_agent::{agent::Agent, cli::Args, config::Config};

fn main() {
    if let Err(err) = run() {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args = Args::parse(std::env::args().skip(1).collect())?;
    let config = Config::load(args)?;
    let mut agent = Agent::new(config)?;
    let answer = agent.run()?;
    if !answer.trim().is_empty() {
        println!("{answer}");
    }
    Ok(())
}
