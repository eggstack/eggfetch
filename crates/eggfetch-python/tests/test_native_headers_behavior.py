"""Native header conversion and iteration behavior."""

from __future__ import annotations

import http.server
import json
import threading

import pytest

import eggfetch
from conftest import _ThreadingHTTPServer


class _Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):  # noqa: N802 - stdlib protocol callback
        body = json.dumps(
            {
                "x_dup": self.headers.get_all("X-Dup") or [],
            }
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Set-Cookie", "a=1; Path=/")
        self.send_header("Set-Cookie", "b=2; Path=/")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, format, *args):
        pass


@pytest.fixture(scope="module")
def server() -> str:
    srv = _ThreadingHTTPServer(("127.0.0.1", 0), _Handler)
    thread = threading.Thread(target=srv.serve_forever, daemon=True)
    thread.start()
    try:
        yield f"http://127.0.0.1:{srv.server_address[1]}"
    finally:
        srv.shutdown()


def test_repeated_request_headers_reach_wire(server: str) -> None:
    response = eggfetch.get(
        server,
        headers=[("X-Dup", "one"), ("X-Dup", "two")],
    )
    assert json.loads(response.text)["x_dup"] == ["one", "two"]


def test_native_headers_iter_returns_iterator(server: str) -> None:
    headers = eggfetch.get(server).headers
    iterator = iter(headers)
    assert iter(iterator) is iterator
    assert list(iterator) == headers.keys()
    assert list(headers) == headers.keys()


def test_native_headers_for_loop_matches_per_pair_keys(server: str) -> None:
    headers = eggfetch.get(server).headers
    collected = []
    for name in headers:
        collected.append(name)
    assert collected == headers.keys()
    assert len(headers) == len(headers.keys())
    assert collected.count("set-cookie") == 2
