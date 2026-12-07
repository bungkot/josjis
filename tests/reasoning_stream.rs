//! End-to-end tests for reasoning/answer stream separation.
//!
//! Each test starts a tiny local SSE server, runs the real `josjis` binary
//! against it, and inspects both stdout and stderr. No network access and no
//! real API key are required.

use std::net::SocketAddr;
use std::process::ExitStatus;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

const REASONING: &str = "Let me think.";
const ANSWER: &str = "Hello from mock.";

const SSE_BODY: &str = concat!(
    "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Let me \"},\"finish_reason\":null}]}\n\n",
    "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"think.\"},\"finish_reason\":null}]}\n\n",
    "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"},\"finish_reason\":null}]}\n\n",
    "data: {\"choices\":[{\"delta\":{\"content\":\"from mock.\"},\"finish_reason\":null}]}\n\n",
    "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
    "data: [DONE]\n\n",
);

/// Serve exactly one SSE response and return the JSON request body that the
/// client sent.
async fn start_sse_server() -> (SocketAddr, JoinHandle<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();

    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let request = read_http_request(&mut socket).await;
        let body = request
            .split_once("\r\n\r\n")
            .map(|(_, body)| body.to_owned())
            .unwrap_or_default();

        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\n\r\n{}",
            SSE_BODY.len(),
            SSE_BODY,
        );
        socket.write_all(response.as_bytes()).await.unwrap();
        socket.shutdown().await.unwrap();

        serde_json::from_str(&body).expect("request body should be JSON")
    });

    (address, handle)
}

async fn read_http_request(socket: &mut TcpStream) -> String {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 4096];

    loop {
        let read = socket.read(&mut chunk).await.unwrap();
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);

        if let Some(header_end) = find(&buffer, b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&buffer[..header_end]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);

            if buffer.len() >= header_end + 4 + content_length {
                break;
            }
        }
    }

    String::from_utf8_lossy(&buffer).into_owned()
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

struct Run {
    stdout: String,
    stderr: String,
    status: ExitStatus,
}

/// Run the compiled CLI with the tuned generation parameters plus any extra
/// flags. The working directory is a temp directory so a developer's `.env`
/// cannot leak into the test.
async fn run_cli(address: SocketAddr, extra: &[&str]) -> Run {
    let base_url = format!("http://{address}/v1");
    let mut args = vec![
        "--base-url",
        &base_url,
        "--model",
        "test-model",
        "--temperature",
        "0.5",
        "--top-p",
        "0.8",
        "--top-k",
        "20",
        "--max-tokens",
        "64",
        "--frequency-penalty",
        "0.1",
        "--presence-penalty",
        "0.2",
        "--seed",
        "7",
        "--stop",
        "END",
    ];
    args.extend_from_slice(extra);
    args.push("hello");

    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_josjis"))
        .args(&args)
        .env("NVIDIA_API_KEY", "test-key")
        .current_dir(std::env::temp_dir())
        .output()
        .await
        .unwrap();

    Run {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        status: output.status,
    }
}

#[tokio::test]
async fn reasoning_goes_to_stderr_and_only_the_answer_goes_to_stdout() {
    let (address, server) = start_sse_server().await;

    let run = run_cli(address, &["--show-reasoning"]).await;
    let request = server.await.unwrap();

    assert!(run.status.success(), "stderr: {}", run.stderr);
    assert_eq!(run.stdout, format!("{ANSWER}\n"));
    assert!(
        run.stderr.contains(&format!("[thinking] {REASONING}")),
        "stderr was: {:?}",
        run.stderr
    );
    assert!(
        !run.stderr.contains(ANSWER),
        "reasoning output must not contain the answer: {:?}",
        run.stderr
    );

    // The tuned parameters must reach the provider in the request body.
    assert_eq!(request["model"], json!("test-model"));
    assert_eq!(request["stream"], json!(true));
    assert_eq!(request["temperature"], json!(0.5));
    assert_eq!(request["top_p"], json!(0.8));
    assert_eq!(request["top_k"], json!(20));
    assert_eq!(request["max_tokens"], json!(64));
    assert_eq!(request["frequency_penalty"], json!(0.1));
    assert_eq!(request["presence_penalty"], json!(0.2));
    assert_eq!(request["seed"], json!(7));
    assert_eq!(request["stop"], json!(["END"]));
    assert_eq!(request["messages"][0]["role"], json!("user"));
    assert_eq!(request["messages"][0]["content"], json!("hello"));
}

#[tokio::test]
async fn no_reasoning_keeps_stderr_empty() {
    let (address, server) = start_sse_server().await;

    let run = run_cli(address, &["--no-reasoning"]).await;
    let _ = server.await.unwrap();

    assert!(run.status.success(), "stderr: {}", run.stderr);
    assert_eq!(run.stdout, format!("{ANSWER}\n"));
    assert_eq!(run.stderr, "");
}

#[tokio::test]
async fn reasoning_is_hidden_by_default_when_stderr_is_not_a_terminal() {
    let (address, server) = start_sse_server().await;

    let run = run_cli(address, &[]).await;
    let _ = server.await.unwrap();

    assert!(run.status.success(), "stderr: {}", run.stderr);
    assert_eq!(run.stdout, format!("{ANSWER}\n"));
    assert_eq!(run.stderr, "");
}
