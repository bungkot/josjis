mod cli;
mod config;

use clap::Parser;
use cli::Cli;
use config::Config;

fn main() {
    dotenvy::dotenv().ok();

    let cli = Cli::parse();

    let default_filter = if cli.verbose { "debug" } else { "info" };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_filter)),
        )
        .init();

    let config = Config::from_env();
    let model = cli.model.as_deref().unwrap_or(&config.model);
    let prompt = cli.prompt.as_deref().unwrap_or("(empty)");

    println!("Josjis - minimal CLI agent");
    println!("prompt : {prompt}");
    println!("model  : {model}");
    println!("base   : {}", config.base_url);
    println!(
        "api key: {}",
        if config.api_key.is_some() {
            "yes"
        } else {
            "no"
        }
    );

    if let Some(prompt) = &cli.prompt {
        tracing::debug!(prompt = %prompt, "prompt received");
    }
}
