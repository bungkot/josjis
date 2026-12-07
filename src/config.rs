const DEFAULT_BASE_URL: &str = "https://integrate.api.nvidia.com/v1/chat/completions";
const DEFAULT_MODEL: &str = "z-ai/glm-5.3-flash";

pub struct Config {
    pub api_key: Option<String>,
    pub base_url: String,
    pub model: String,
}

impl Config {
    pub fn from_env() -> Self {
        Self {
            api_key: std::env::var("NVIDIA_API_KEY")
                .ok()
                .filter(|value| !value.is_empty()),
            base_url: std::env::var("NVIDIA_BASE_URL")
                .unwrap_or_else(|_| DEFAULT_BASE_URL.to_string()),
            model: std::env::var("NVIDIA_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.to_string()),
        }
    }
}
