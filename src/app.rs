use std::io::{self, IsTerminal, Write};
use std::time::Duration;

use futures_util::StreamExt;

use crate::cli::Cli;
use crate::config::{Config, ConfigError};
use crate::domain::conversation::Conversation;
use crate::domain::message::{ContentBlock, Message};
use crate::provider::mock::MockProvider;
use crate::provider::openai::{OpenAiProvider, ProviderOptions};
use crate::provider::{ChatRequest, Provider, ProviderError, StreamEvent};

const MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
const MAX_TIMEOUT_SECS: u64 = 24 * 60 * 60;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("no prompt provided; pass a prompt argument (see --help)")]
    MissingPrompt,
    #[error("NVIDIA_API_KEY is not set (use --mock for an offline run)")]
    MissingApiKey,
    #[error("temperature must be finite and between 0.0 and 2.0, got {0}")]
    InvalidTemperature(f32),
    #[error("max tokens must be greater than zero")]
    InvalidMaxTokens,
    #[error("top-p must be finite and between 0.0 and 1.0, got {0}")]
    InvalidTopP(f32),
    #[error("top-k must be greater than zero")]
    InvalidTopK,
    #[error("frequency penalty must be finite and between -2.0 and 2.0, got {0}")]
    InvalidFrequencyPenalty(f32),
    #[error("presence penalty must be finite and between -2.0 and 2.0, got {0}")]
    InvalidPresencePenalty(f32),
    #[error("stop sequences must not be empty")]
    InvalidStop,
    #[error("timeouts must be greater than zero")]
    InvalidTimeout,
    #[error("overall timeout must be at most 86400 seconds, got {0}")]
    TimeoutTooLarge(u64),
    #[error("model must not be empty")]
    EmptyModel,
    #[error("configuration error: {0}")]
    Config(#[from] ConfigError),
    #[error("provider error: {0}")]
    Provider(#[from] ProviderError),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("provider output exceeded {limit} bytes")]
    OutputTooLarge { limit: usize },
    #[error("interrupted")]
    Interrupted,
    #[error("request timed out after {seconds}s (set --timeout 0 to disable)")]
    Timeout { seconds: u64 },
}

impl AppError {
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::MissingPrompt
            | Self::Config(_)
            | Self::InvalidTemperature(_)
            | Self::InvalidMaxTokens
            | Self::InvalidTopP(_)
            | Self::InvalidTopK
            | Self::InvalidFrequencyPenalty(_)
            | Self::InvalidPresencePenalty(_)
            | Self::InvalidStop
            | Self::InvalidTimeout
            | Self::TimeoutTooLarge(_)
            | Self::EmptyModel => 2,
            Self::MissingApiKey => 3,
            Self::Provider(ProviderError::Http { status, .. })
                if status.as_u16() == 401 || status.as_u16() == 403 =>
            {
                4
            }
            Self::Provider(ProviderError::Request(_))
            | Self::Provider(ProviderError::ClientBuild(_))
            | Self::Timeout { .. } => 5,
            Self::Provider(_) => 6,
            Self::Interrupted => 130,
            Self::Io(_) | Self::OutputTooLarge { .. } => 1,
        }
    }
}

pub async fn run(cli: Cli) -> Result<(), AppError> {
    let mut out = io::BufWriter::new(io::stdout());
    let mut err = io::BufWriter::new(io::stderr());
    run_with_writers(cli, &mut out, &mut err).await
}

pub async fn run_with_writer<W: Write>(cli: Cli, out: &mut W) -> Result<(), AppError> {
    let config = Config::from_env();
    run_with_config(cli, config, out).await
}

pub async fn run_with_writers<W: Write, E: Write>(
    cli: Cli,
    out: &mut W,
    err: &mut E,
) -> Result<(), AppError> {
    let config = Config::from_env();
    run_with_config_writers(cli, config, out, err).await
}

/// Run the CLI against an explicit configuration instead of the process
/// environment. Useful for embedding and tests.
pub async fn run_with_config<W: Write>(
    cli: Cli,
    config: Config,
    out: &mut W,
) -> Result<(), AppError> {
    let mut err = io::sink();
    run_with_config_writers(cli, config, out, &mut err).await
}

/// Run the CLI with explicit stdout and stderr writers. Reasoning traces are
/// written to `err`; `out` receives only the final answer.
pub async fn run_with_config_writers<W: Write, E: Write>(
    cli: Cli,
    config: Config,
    out: &mut W,
    err: &mut E,
) -> Result<(), AppError> {
    let model = cli.model.clone().unwrap_or_else(|| config.model.clone());
    let base_url = cli.base_url.as_deref().unwrap_or(&config.base_url);

    let Some(prompt) = cli.prompt.clone() else {
        print_summary(&config, base_url, &model, "(empty)", out)?;
        if !flush(out)? {
            return Ok(());
        }
        return Err(AppError::MissingPrompt);
    };

    if model.trim().is_empty() {
        return Err(AppError::EmptyModel);
    }
    if let Some(temperature) = cli.temperature
        && (!temperature.is_finite() || !(0.0..=2.0).contains(&temperature))
    {
        return Err(AppError::InvalidTemperature(temperature));
    }
    if cli.max_tokens == Some(0) {
        return Err(AppError::InvalidMaxTokens);
    }
    if let Some(top_p) = cli.top_p
        && (!top_p.is_finite() || !(0.0..=1.0).contains(&top_p))
    {
        return Err(AppError::InvalidTopP(top_p));
    }
    if cli.top_k == Some(0) {
        return Err(AppError::InvalidTopK);
    }
    if let Some(penalty) = cli.frequency_penalty
        && (!penalty.is_finite() || !(-2.0..=2.0).contains(&penalty))
    {
        return Err(AppError::InvalidFrequencyPenalty(penalty));
    }
    if let Some(penalty) = cli.presence_penalty
        && (!penalty.is_finite() || !(-2.0..=2.0).contains(&penalty))
    {
        return Err(AppError::InvalidPresencePenalty(penalty));
    }
    if cli.stop.iter().any(String::is_empty) {
        return Err(AppError::InvalidStop);
    }
    if cli.connect_timeout == 0 || cli.read_timeout == 0 {
        return Err(AppError::InvalidTimeout);
    }
    if cli.timeout > MAX_TIMEOUT_SECS {
        return Err(AppError::TimeoutTooLarge(cli.timeout));
    }

    let mut reasoning = ReasoningOutput::new(err, reasoning_enabled(&cli), reasoning_color(&cli));

    tracing::debug!(model = %model, mock = cli.mock, "starting provider stream");

    let provider: Box<dyn Provider> = if cli.mock {
        Box::new(MockProvider::new())
    } else {
        let base_url = Config::parse_base_url(base_url)?;
        let api_key = config.api_key.ok_or(AppError::MissingApiKey)?;
        let options = ProviderOptions::default()
            .with_timeouts(
                Duration::from_secs(cli.connect_timeout),
                Duration::from_secs(cli.read_timeout),
            )
            .with_max_retries(cli.max_retries);
        Box::new(OpenAiProvider::with_options(
            base_url.as_str(),
            api_key,
            options,
        )?)
    };

    let mut conversation = Conversation::new();
    conversation.push(Message::user(prompt));

    let mut request = ChatRequest::new(model.clone(), conversation.clone());
    if let Some(temperature) = cli.temperature {
        request = request.with_temperature(temperature);
    }
    if let Some(max_tokens) = cli.max_tokens {
        request = request.with_max_tokens(max_tokens);
    }
    if let Some(top_p) = cli.top_p {
        request = request.with_top_p(top_p);
    }
    if let Some(top_k) = cli.top_k {
        request = request.with_top_k(top_k);
    }
    if let Some(frequency_penalty) = cli.frequency_penalty {
        request = request.with_frequency_penalty(frequency_penalty);
    }
    if let Some(presence_penalty) = cli.presence_penalty {
        request = request.with_presence_penalty(presence_penalty);
    }
    if let Some(seed) = cli.seed {
        request = request.with_seed(seed);
    }
    if !cli.stop.is_empty() {
        request = request.with_stop(cli.stop.clone());
    }

    let deadline =
        (cli.timeout > 0).then(|| tokio::time::Instant::now() + Duration::from_secs(cli.timeout));
    let timeout = async move {
        match deadline {
            Some(deadline) => tokio::time::sleep_until(deadline).await,
            None => std::future::pending::<()>().await,
        }
    };
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);
    tokio::pin!(timeout);

    let mut stream = tokio::select! {
        _ = &mut ctrl_c => return Err(AppError::Interrupted),
        _ = &mut timeout => return Err(AppError::Timeout { seconds: cli.timeout }),
        result = provider.stream(request) => result?,
    };
    let mut reply = String::new();
    let mut interrupted = false;

    loop {
        tokio::select! {
            _ = &mut ctrl_c => {
                interrupted = true;
                break;
            }
            _ = &mut timeout => {
                reasoning.finish();
                let _ = flush(out);
                return Err(AppError::Timeout { seconds: cli.timeout });
            }
            event = stream.next() => {
                let Some(event) = event else {
                    break;
                };

                match event? {
                    StreamEvent::TextDelta(text) => {
                        reasoning.finish();
                        if reply.len().saturating_add(text.len()) > MAX_OUTPUT_BYTES {
                            return Err(AppError::OutputTooLarge {
                                limit: MAX_OUTPUT_BYTES,
                            });
                        }
                        if !write_text(out, &text)? || !flush(out)? {
                            return Ok(());
                        }
                        reply.push_str(&text);
                    }
                    StreamEvent::ReasoningDelta(text) => {
                        reasoning.push(&text);
                    }
                    StreamEvent::Refusal(text) => {
                        tracing::warn!(%text, "provider refused the request");
                    }
                    StreamEvent::ToolCallDelta { index, name, .. } => {
                        tracing::debug!(index, ?name, "tool call delta received");
                    }
                    StreamEvent::Usage {
                        prompt_tokens,
                        completion_tokens,
                        total_tokens,
                    } => {
                        tracing::debug!(
                            prompt_tokens,
                            completion_tokens,
                            total_tokens,
                            "provider usage"
                        );
                    }
                    StreamEvent::Finished { reason } => {
                        tracing::debug!(%reason, "provider finished");
                    }
                }
            }
        }
    }

    reasoning.finish();

    if interrupted {
        let _ = writeln!(out);
        let _ = out.flush();
        return Err(AppError::Interrupted);
    }

    if !write_text(out, "\n")? {
        return Ok(());
    }
    if !flush(out)? {
        return Ok(());
    }

    conversation.push(Message::assistant(vec![ContentBlock::text(reply)]));
    tracing::debug!(messages = conversation.len(), "conversation updated");

    Ok(())
}

fn print_summary<W: Write>(
    config: &Config,
    base_url: &str,
    model: &str,
    prompt: &str,
    out: &mut W,
) -> Result<(), AppError> {
    writeln!(out, "Josjis - minimal CLI agent")?;
    writeln!(out, "prompt : {prompt}")?;
    writeln!(out, "model  : {model}")?;
    writeln!(out, "base   : {base_url}")?;
    writeln!(
        out,
        "api key: {}",
        if config.api_key.is_some() {
            "yes"
        } else {
            "no"
        }
    )?;
    Ok(())
}

fn write_text<W: Write>(out: &mut W, text: &str) -> Result<bool, AppError> {
    match out.write_all(text.as_bytes()) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn flush<W: Write>(out: &mut W) -> Result<bool, AppError> {
    match out.flush() {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Whether reasoning deltas should be shown. Explicit flags win; otherwise
/// reasoning is shown only when stderr is an interactive terminal so piped
/// output stays clean.
fn reasoning_enabled(cli: &Cli) -> bool {
    if cli.show_reasoning {
        true
    } else if cli.no_reasoning {
        false
    } else {
        io::stderr().is_terminal()
    }
}

fn reasoning_color(cli: &Cli) -> bool {
    !cli.no_color && io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}

/// Streams reasoning deltas to stderr without disturbing the answer on stdout.
struct ReasoningOutput<'a, E: Write> {
    err: &'a mut E,
    enabled: bool,
    color: bool,
    open: bool,
}

impl<'a, E: Write> ReasoningOutput<'a, E> {
    fn new(err: &'a mut E, enabled: bool, color: bool) -> Self {
        Self {
            err,
            enabled,
            color,
            open: false,
        }
    }

    fn push(&mut self, text: &str) {
        if !self.enabled || text.is_empty() {
            return;
        }
        if !self.open {
            if self.color {
                let _ = self.err.write_all(b"\x1b[2m");
            }
            let _ = self.err.write_all(b"[thinking] ");
            self.open = true;
        }
        let _ = self.err.write_all(text.as_bytes());
        let _ = self.err.flush();
    }

    fn finish(&mut self) {
        if !self.open {
            return;
        }
        if self.color {
            let _ = self.err.write_all(b"\x1b[0m");
        }
        let _ = self.err.write_all(b"\n");
        let _ = self.err.flush();
        self.open = false;
    }
}

impl<E: Write> Drop for ReasoningOutput<'_, E> {
    fn drop(&mut self) {
        if self.color && self.open {
            let _ = self.err.write_all(b"\x1b[0m");
            let _ = self.err.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(enabled: bool, color: bool, chunks: &[&str]) -> String {
        let mut buffer = Vec::new();
        {
            let mut reasoning = ReasoningOutput::new(&mut buffer, enabled, color);
            for chunk in chunks {
                reasoning.push(chunk);
            }
            reasoning.finish();
        }
        String::from_utf8(buffer).unwrap()
    }

    #[test]
    fn prefixes_reasoning_and_terminates_it_with_a_newline() {
        assert_eq!(
            render(true, false, &["think ", "more"]),
            "[thinking] think more\n"
        );
    }

    #[test]
    fn stays_silent_when_disabled() {
        assert_eq!(render(false, false, &["think"]), "");
    }

    #[test]
    fn dims_reasoning_when_color_is_enabled() {
        assert_eq!(
            render(true, true, &["think"]),
            "\x1b[2m[thinking] think\x1b[0m\n"
        );
    }

    #[test]
    fn emits_nothing_without_reasoning_deltas() {
        assert_eq!(render(true, false, &[]), "");
    }
}
