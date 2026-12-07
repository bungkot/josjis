use std::io::{self, Write};

use clap::Parser;
use josjis::app;
use josjis::cli::Cli;
use josjis::config::Config;

fn test_config() -> Config {
    Config {
        api_key: None,
        base_url: "https://env.example/v1".to_owned(),
        model: "env-model".to_owned(),
    }
}

#[tokio::test]
async fn mock_provider_writes_the_reply() {
    let cli = Cli::try_parse_from(["josjis", "--mock", "halo"]).unwrap();
    let mut output = Vec::new();

    app::run_with_writer(cli, &mut output).await.unwrap();

    assert_eq!(
        String::from_utf8(output).unwrap(),
        "(mock) kamu mengirim: halo\n"
    );
}

#[tokio::test]
async fn broken_pipe_is_not_an_error() {
    let cli = Cli::try_parse_from(["josjis", "--mock", "halo"]).unwrap();

    app::run_with_writer(cli, &mut BrokenPipe).await.unwrap();
}

#[tokio::test]
async fn missing_prompt_returns_a_usage_error() {
    let cli = Cli::try_parse_from(["josjis", "--mock"]).unwrap();
    let mut output = Vec::new();

    let error = app::run_with_writer(cli, &mut output).await.unwrap_err();

    assert_eq!(error.exit_code(), 2);
    assert!(
        String::from_utf8(output)
            .unwrap()
            .contains("prompt : (empty)")
    );
}

#[tokio::test]
async fn cli_overrides_injected_config_in_the_summary() {
    let cli = Cli::try_parse_from([
        "josjis",
        "--model",
        "cli-model",
        "--base-url",
        "https://cli.example/v1",
    ])
    .unwrap();
    let mut output = Vec::new();

    let error = app::run_with_config(cli, test_config(), &mut output)
        .await
        .unwrap_err();

    assert_eq!(error.exit_code(), 2);
    let text = String::from_utf8(output).unwrap();
    assert!(text.contains("model  : cli-model"));
    assert!(text.contains("base   : https://cli.example/v1"));
}

#[tokio::test]
async fn injected_config_supplies_defaults() {
    let cli = Cli::try_parse_from(["josjis"]).unwrap();
    let mut output = Vec::new();

    let error = app::run_with_config(cli, test_config(), &mut output)
        .await
        .unwrap_err();

    assert_eq!(error.exit_code(), 2);
    let text = String::from_utf8(output).unwrap();
    assert!(text.contains("model  : env-model"));
    assert!(text.contains("base   : https://env.example/v1"));
    assert!(text.contains("api key: no"));
}

#[tokio::test]
async fn missing_api_key_uses_the_injected_config() {
    let cli = Cli::try_parse_from(["josjis", "halo"]).unwrap();
    let mut output = Vec::new();

    let error = app::run_with_config(cli, test_config(), &mut output)
        .await
        .unwrap_err();

    assert_eq!(error.exit_code(), 3);
    assert!(output.is_empty());
}

#[tokio::test]
async fn rejects_an_excessive_overall_timeout() {
    let cli = Cli::try_parse_from(["josjis", "--mock", "--timeout", "86401", "halo"]).unwrap();
    let mut output = Vec::new();

    let error = app::run_with_config(cli, test_config(), &mut output)
        .await
        .unwrap_err();

    assert_eq!(error.exit_code(), 2);
}

#[tokio::test]
async fn rejects_invalid_generation_parameters() {
    let cases = [
        vec!["--top-p", "1.1"],
        vec!["--top-k", "0"],
        vec!["--frequency-penalty", "2.5"],
        vec!["--presence-penalty", "-2.5"],
        vec!["--stop", ""],
    ];

    for args in cases {
        let mut argv = vec!["josjis", "--mock"];
        argv.extend(args.iter().copied());
        argv.push("halo");

        let cli = Cli::try_parse_from(argv).unwrap();
        let mut output = Vec::new();

        let error = app::run_with_config(cli, test_config(), &mut output)
            .await
            .unwrap_err();

        assert_eq!(error.exit_code(), 2, "args: {args:?}");
    }
}

struct BrokenPipe;

impl Write for BrokenPipe {
    fn write(&mut self, _buffer: &[u8]) -> io::Result<usize> {
        Err(io::Error::from(io::ErrorKind::BrokenPipe))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
