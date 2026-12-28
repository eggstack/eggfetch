"""Multipart request delivery through sync and async compat transports."""

from __future__ import annotations

import http.server
import json
import socketserver
import threading

import pytest

from eggfetch.compat.httpx import AsyncHTTPTransport, HTTPTransport, Request


class _MultipartHandler(http.server.BaseHTTPRequestHandler):
    def _echo(self, method: str) -> None:
        content_length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(content_length)
        payload = json.dumps(
            {
                "method": method,
                "content_type": self.headers.get("Content-Type", ""),
                "body": body.decode("utf-8", errors="replace"),
            }
        ).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def do_POST(self) -> None:  # noqa: N802 - stdlib protocol callback
        self._echo("POST")

    def do_PUT(self) -> None:  # noqa: N802 - stdlib protocol callback
        self._echo("PUT")

    def do_PATCH(self) -> None:  # noqa: N802 - stdlib protocol callback
        self._echo("PATCH")

    def log_message(self, format: str, *args) -> None:
        pass


class _ThreadedHTTPServer(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True


@pytest.fixture(scope="module")
def server() -> str:
    srv = _ThreadedHTTPServer(("127.0.0.1", 0), _MultipartHandler)
    thread = threading.Thread(target=srv.serve_forever, daemon=True)
    thread.start()
    try:
        yield f"http://127.0.0.1:{srv.server_address[1]}/upload"
    finally:
        srv.shutdown()
        srv.server_close()


class TestMultipartRequestHeaders:
    def test_files_do_not_inject_zero_content_length(self):
        request = Request(
            "POST",
            "http://example.com/upload",
            files={"file": ("a.txt", b"content", "text/plain")},
        )
        assert "content-length" not in request.headers

    def test_empty_post_keeps_zero_content_length(self):
        request = Request("POST", "http://example.com/upload")
        assert request.headers["content-length"] == "0"


class TestSyncTransportMultipart:
    def test_post_files(self, server: str):
        transport = HTTPTransport(trust_env=False)
        request = Request(
            "POST",
            server,
            files={"file": ("a.txt", b"file-content", "text/plain")},
        )
        response = transport.handle_request(request)
        response.read()
        assert response.status_code == 200
        assert "multipart/form-data; boundary=" in response.json()["content_type"]
        assert "file-content" in response.json()["body"]

    def test_post_data_and_files(self, server: str):
        transport = HTTPTransport(trust_env=False)
        request = Request(
            "POST",
            server,
            data={"field": "value"},
            files={"file": ("a.txt", b"file-content", "text/plain")},
        )
        response = transport.handle_request(request)
        response.read()
        assert response.status_code == 200
        body = response.json()["body"]
        assert 'name="field"' in body
        assert "value" in body
        assert "file-content" in body

    @pytest.mark.parametrize("method", ["PUT", "PATCH"])
    def test_put_patch_files(self, server: str, method: str):
        transport = HTTPTransport(trust_env=False)
        request = Request(
            method,
            server,
            files={"file": ("a.txt", b"file-content", "text/plain")},
        )
        response = transport.handle_request(request)
        response.read()
        assert response.status_code == 200
        assert response.json()["method"] == method
        assert "file-content" in response.json()["body"]


class TestAsyncTransportMultipart:
    @pytest.mark.asyncio
    async def test_post_files(self, server: str):
        transport = AsyncHTTPTransport(trust_env=False)
        request = Request(
            "POST",
            server,
            files={"file": ("a.txt", b"file-content", "text/plain")},
        )
        response = await transport.handle_async_request(request)
        await response.aread()
        assert response.status_code == 200
        assert "file-content" in response.json()["body"]
        await transport.aclose()

    @pytest.mark.asyncio
    async def test_post_data_and_files(self, server: str):
        transport = AsyncHTTPTransport(trust_env=False)
        request = Request(
            "POST",
            server,
            data={"field": "value"},
            files={"file": ("a.txt", b"file-content", "text/plain")},
        )
        response = await transport.handle_async_request(request)
        await response.aread()
        assert response.status_code == 200
        body = response.json()["body"]
        assert 'name="field"' in body
        assert "value" in body
        await transport.aclose()
