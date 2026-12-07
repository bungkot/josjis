use std::path::PathBuf;

use clap::Parser;

#[derive(Parser, Debug)]
#[command(
    name = "josjis",
    version,
    about = "Minimal streaming CLI agent",
    long_about = "A minimal streaming CLI agent for OpenAI-compatible chat-completions APIs."
)]
pub struct Cli {
    /// Prompt to send to the model.
    #[arg(value_name = "PROMPT")]
    pub prompt: Option<String>,

    /// Model name (overrides NVIDIA_MODEL).
    #[arg(long, short, value_name = "MODEL")]
    pub model: Option<String>,

    /// Enable debug logs.
    #[arg(long, short)]
    pub verbose: bool,

    /// API base URL or full /chat/completions URL.
    #[arg(long, short, value_name = "BASE_URL")]
    pub base_url: Option<String>,

    /// Sampling temperature, between 0.0 and 2.0.
    #[arg(
        long,
        short = 'p',
        visible_alias = "parameter",
        value_name = "TEMPERATURE"
    )]
    pub temperature: Option<f32>,

    /// Maximum number of tokens to generate.
    #[arg(long, value_name = "TOKENS")]
    pub max_tokens: Option<u32>,

    /// Nucleus sampling probability mass, between 0.0 and 1.0.
    #[arg(long, value_name = "PROBABILITY")]
    pub top_p: Option<f32>,

    /// Top-k sampling cutoff; values above zero keep the k most likely tokens.
    #[arg(long, value_name = "K")]
    pub top_k: Option<u32>,

    /// Frequency penalty, between -2.0 and 2.0.
    #[arg(long, value_name = "PENALTY", allow_hyphen_values = true)]
    pub frequency_penalty: Option<f32>,

    /// Presence penalty, between -2.0 and 2.0.
    #[arg(long, value_name = "PENALTY", allow_hyphen_values = true)]
    pub presence_penalty: Option<f32>,

    /// Random seed for reproducible sampling where supported.
    #[arg(long, value_name = "SEED")]
    pub seed: Option<u64>,

    /// Stop sequence; repeat the flag to provide more than one.
    #[arg(long, value_name = "TEXT", action = clap::ArgAction::Append)]
    pub stop: Vec<String>,

    /// TCP connect timeout in seconds.
    #[arg(long, value_name = "SECONDS", default_value_t = 10)]
    pub connect_timeout: u64,

    /// Per-read timeout in seconds.
    #[arg(long, value_name = "SECONDS", default_value_t = 30)]
    pub read_timeout: u64,

    /// Overall request timeout in seconds, including retries (0 disables).
    #[arg(long, value_name = "SECONDS", default_value_t = 300)]
    pub timeout: u64,

    /// Number of retries for transient HTTP/network errors.
    #[arg(long, value_name = "COUNT", default_value_t = 3)]
    pub max_retries: u32,

    /// Load environment variables from this file.
    #[arg(long, value_name = "PATH")]
    pub env_file: Option<PathBuf>,

    /// Disable ANSI colors (also honoured via NO_COLOR).
    #[arg(long)]
    pub no_color: bool,

    /// Stream the model's reasoning to stderr as it arrives.
    ///
    /// By default reasoning is shown only when stderr is a terminal.
    #[arg(long, conflicts_with = "no_reasoning")]
    pub show_reasoning: bool,

    /// Never stream reasoning, even when stderr is a terminal.
    #[arg(long, conflicts_with = "show_reasoning")]
    pub no_reasoning: bool,

    /// Use the offline mock provider instead of calling the API.
    #[arg(long)]
    pub mock: bool,
}
