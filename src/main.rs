mod cli;
mod config;
mod domain;
mod provider;

use std::io::Write;

use anyhow::{Context, Result};
use clap::Parser;
use futures_util::StreamExt;

use cli::Cli;
use config::Config;
use domain::conversation::Conversation;
use domain::message::{ContentBlock, Message};
use provider::mock::MockProvider;
use provider::openai::OpenAiProvider;
use provider::{ChatRequest, Provider, StreamEvent};

#[tokio::main]
async fn main() -> Result<()> {
    dotenvy::dotenv().ok();

    let cli = Cli::parse();

    let default_filter = if cli.verbose { "debug" } else { "info" };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_filter)),
        )
        .with_writer(std::io::stderr)
        .init();

    let config = Config::from_env();
    let model = cli.model.clone().unwrap_or_else(|| config.model.clone());

    let Some(prompt) = cli.prompt.clone() else {
        print_summary(&config, &model, "(empty)");
        return Ok(());
    };

    tracing::debug!(model = %model, mock = cli.mock, "starting provider stream");

    let provider: Box<dyn Provider> = if cli.mock {
        Box::new(MockProvider::new())
    } else {
        let api_key = config
            .api_key
            .clone()
            .context("NVIDIA_API_KEY is not set (use --mock for an offline run)")?;
        Box::new(OpenAiProvider::new(&config.base_url, api_key))
    };

    let mut conversation = Conversation::new();
    conversation.push(Message::user(prompt));

    let mut request = ChatRequest::new(model, conversation.clone());
    if let Some(temperature) = cli.parameter {
        request = request.with_temperature(temperature);
    }

    let mut stream = provider
        .stream(request)
        .await
        .context("failed to start provider stream")?;

    let mut reply = String::new();
    while let Some(event) = stream.next().await {
        match event? {
            StreamEvent::TextDelta(text) => {
                print!("{text}");
                std::io::stdout().flush()?;
                reply.push_str(&text);
            }
            StreamEvent::ToolCallDelta { index, name, .. } => {
                // Tool execution arrives in Phase 3; for now just surface it.
                tracing::debug!(index, ?name, "tool call delta received");
            }
            StreamEvent::Finished { reason } => {
                tracing::debug!(%reason, "provider finished");
            }
        }
    }
    println!();

    conversation.push(Message::assistant(vec![ContentBlock::text(reply)]));
    tracing::debug!(messages = conversation.len(), "conversation updated");

    Ok(())
}

fn print_summary(config: &Config, model: &str, prompt: &str) {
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
}
