#!/usr/bin/env python3
"""Tiny OpenAI-compatible SSE server for the functional workflow.

It validates the tuned generation parameters and streams reasoning deltas
followed by answer deltas. No API key or outbound network is involved.
"""

import json
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

REASONING = ["Let me ", "think."]
ANSWER = ["Hello ", "from mock."]

EXPECTED = {
    "model": "test-model",
    "stream": True,
    "temperature": 0.5,
    "top_p": 0.8,
    "top_k": 20,
    "max_tokens": 64,
    "frequency_penalty": 0.1,
    "presence_penalty": 0.2,
    "seed": 7,
    "stop": ["END"],
}


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self) -> None:  # noqa: N802 (stdlib naming)
        if self.path.rstrip("/").endswith("/health"):
            payload = b"ok"
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)
        else:
            self.send_error(404)

    def do_POST(self) -> None:  # noqa: N802 (stdlib naming)
        if not self.path.rstrip("/").endswith("/chat/completions"):
            self.send_error(404)
            return

        length = int(self.headers.get("Content-Length", "0"))
        try:
            body = json.loads(self.rfile.read(length))
        except json.JSONDecodeError:
            self.send_error(400, "invalid JSON")
            return

        problems = [
            f"{key}={body.get(key)!r} (expected {expected!r})"
            for key, expected in EXPECTED.items()
            if body.get(key) != expected
        ]
        if problems:
            message = "invalid request: " + "; ".join(problems)
            self._json_error(message)
            print("rejected: " + message, flush=True)
            return

        print(
            "accepted: model=%s temperature=%s top_p=%s top_k=%s max_tokens=%s"
            % (
                body.get("model"),
                body.get("temperature"),
                body.get("top_p"),
                body.get("top_k"),
                body.get("max_tokens"),
            ),
            flush=True,
        )

        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()

        for text in REASONING:
            self._write_event({"choices": [{"delta": {"reasoning_content": text}, "finish_reason": None}]})
        for text in ANSWER:
            self._write_event({"choices": [{"delta": {"content": text}, "finish_reason": None}]})
        self._write_event({"choices": [{"delta": {}, "finish_reason": "stop"}]})
        self._write_event("[DONE]")

        self.wfile.write(b"0\r\n\r\n")
        self.wfile.flush()

    def _json_error(self, message: str) -> None:
        payload = json.dumps({"error": {"message": message, "code": "bad_request"}}).encode()
        self.send_response(400)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)
        self.wfile.flush()

    def _write_event(self, event: object) -> None:
        data = event if isinstance(event, str) else json.dumps(event)
        chunk = f"data: {data}\n\n".encode()
        self.wfile.write(f"{len(chunk):X}\r\n".encode() + chunk + b"\r\n")
        self.wfile.flush()
        time.sleep(0.05)

    def log_message(self, fmt: str, *args: object) -> None:
        print("mock: " + (fmt % args), flush=True)


def main() -> None:
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 18080
    server = ThreadingHTTPServer(("127.0.0.1", port), Handler)
    print(f"mock provider listening on http://127.0.0.1:{port}", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
