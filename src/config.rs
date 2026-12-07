use secrecy::SecretString;
use url::Url;

const DEFAULT_BASE_URL: &str = "https://integrate.api.nvidia.com/v1";
const DEFAULT_MODEL: &str = "z-ai/glm-5.3-flash";

#[derive(Debug)]
pub struct Config {
    pub api_key: Option<SecretString>,
    pub base_url: String,
    pub model: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("invalid base URL: {0}")]
    InvalidUrl(#[from] url::ParseError),
    #[error("base URL must use http or https, got {0}")]
    UnsupportedScheme(String),
    #[error("base URL must use https unless it points to localhost, got {0}")]
    InsecureBaseUrl(String),
    #[error("base URL is missing a host")]
    MissingHost,
    #[error("base URL must not contain embedded credentials")]
    CredentialsInUrl,
}

impl Config {
    pub fn from_env() -> Self {
        Self {
            api_key: env_non_empty("NVIDIA_API_KEY").map(SecretString::from),
            base_url: env_non_empty("NVIDIA_BASE_URL")
                .unwrap_or_else(|| DEFAULT_BASE_URL.to_owned()),
            model: env_non_empty("NVIDIA_MODEL").unwrap_or_else(|| DEFAULT_MODEL.to_owned()),
        }
    }

    pub fn parse_base_url(raw: &str) -> Result<Url, ConfigError> {
        let url = Url::parse(raw.trim())?;
        if url.host_str().is_none() {
            return Err(ConfigError::MissingHost);
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(ConfigError::CredentialsInUrl);
        }

        match url.scheme() {
            "https" => Ok(url),
            "http" if is_local_host(&url) => Ok(url),
            "http" => Err(ConfigError::InsecureBaseUrl(raw.to_owned())),
            scheme => Err(ConfigError::UnsupportedScheme(scheme.to_owned())),
        }
    }
}

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

fn is_local_host(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_https_and_local_http() {
        assert_eq!(
            Config::parse_base_url("https://example.com/v1")
                .unwrap()
                .as_str(),
            "https://example.com/v1"
        );
        assert_eq!(
            Config::parse_base_url("http://127.0.0.1:8080")
                .unwrap()
                .as_str(),
            "http://127.0.0.1:8080/"
        );
        assert!(
            Config::parse_base_url("http://[::1]:8080").is_ok(),
            "IPv6 loopback should be treated as local"
        );
    }

    #[test]
    fn rejects_remote_plain_http() {
        let error = Config::parse_base_url("http://example.com").unwrap_err();
        assert!(matches!(error, ConfigError::InsecureBaseUrl(_)));
    }

    #[test]
    fn rejects_unsupported_schemes() {
        let error = Config::parse_base_url("ftp://example.com").unwrap_err();
        assert!(matches!(error, ConfigError::UnsupportedScheme(_)));
    }

    #[test]
    fn rejects_invalid_urls() {
        let error = Config::parse_base_url("not a url").unwrap_err();
        assert!(matches!(error, ConfigError::InvalidUrl(_)));
    }

    #[test]
    fn rejects_embedded_credentials() {
        let error = Config::parse_base_url("https://user:secret@example.com/v1").unwrap_err();
        assert!(matches!(error, ConfigError::CredentialsInUrl));
    }
}
