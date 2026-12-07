use clap::Parser;

#[derive(Parser, Debug)]
#[command(
    name = "josjis",
    version,
    about = "Minimal CLI agent built from scratch"
)]
pub struct Cli {
    #[arg(value_name = "PROMPT")]
    pub prompt: Option<String>,

    #[arg(long, short, value_name = "MODEL")]
    pub model: Option<String>,

    #[arg(long, short)]
    pub verbose: bool,

    #[arg(long, short, value_name = "BASE_URL")]
    pub base_url: Option<String>,

    #[arg(long, short, value_name = "PARAMETER")]
    pub parameter: Option<f32>,

    /// Use the offline mock provider instead of calling NVIDIA.
    #[arg(long)]
    pub mock: bool,
}
