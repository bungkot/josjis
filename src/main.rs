use std::io::IsTerminal;
use std::process::ExitCode;

use clap::Parser;

use josjis::app;
use josjis::cli::Cli;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    load_env(&cli);
    init_tracing(cli.verbose, cli.no_color);

    match app::run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(error.exit_code())
        }
    }
}

fn load_env(cli: &Cli) {
    if let Some(path) = &cli.env_file {
        warn_if_group_or_world_accessible(path);
        if let Err(error) = dotenvy::from_filename(path) {
            eprintln!(
                "warning: failed to load env file {}: {error}",
                path.display()
            );
        }
        return;
    }

    // Only auto-load `.env` in development builds. In release, use
    // `--env-file` or the process environment explicitly.
    if !cfg!(debug_assertions) {
        return;
    }

    match dotenvy::dotenv() {
        Ok(path) => warn_if_group_or_world_accessible(&path),
        Err(error) if error.not_found() => {}
        Err(error) => eprintln!("warning: failed to load .env: {error}"),
    }
}

#[cfg(unix)]
fn warn_if_group_or_world_accessible(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;

    if let Ok(metadata) = std::fs::metadata(path) {
        let mode = metadata.permissions().mode();
        if mode & 0o077 != 0 {
            eprintln!(
                "warning: {} is accessible by other users (mode {:03o}); run `chmod 600 {}`",
                path.display(),
                mode & 0o777,
                path.display()
            );
        }
    }
}

#[cfg(not(unix))]
fn warn_if_group_or_world_accessible(_path: &std::path::Path) {}

fn init_tracing(verbose: bool, no_color: bool) {
    let default_filter = if verbose { "josjis=debug,info" } else { "info" };
    let ansi =
        !no_color && std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none();

    let subscriber = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_filter)),
        )
        .with_writer(std::io::stderr)
        .with_ansi(ansi);

    if let Err(error) = subscriber.try_init() {
        eprintln!("warning: failed to initialize tracing: {error}");
    }
}
