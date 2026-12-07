use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;

/// A server that accepts the request but never replies must not hang the CLI
/// forever when `--timeout` is set.
#[tokio::test]
async fn overall_timeout_exits_with_code_5() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 4096];
        let _ = socket.read(&mut request).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    });

    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_josjis"))
        .args([
            "--base-url",
            &format!("http://{address}"),
            "--timeout",
            "1",
            "halo",
        ])
        .env("NVIDIA_API_KEY", "test-key")
        .output()
        .await
        .unwrap();

    server.abort();

    assert_eq!(output.status.code(), Some(5));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("timed out"),
        "stderr was: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn mock_run_still_succeeds() {
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_josjis"))
        .args(["--mock", "halo"])
        .output()
        .await
        .unwrap();

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "(mock) kamu mengirim: halo\n"
    );
}
