"""Tests for ASGITransport."""
from __future__ import annotations

import pytest
from eggfetch.compat.httpx import AsyncClient, ASGITransport


async def simple_app(scope, receive, send):
    assert scope["type"] == "http"
    method = scope["method"]
    path = scope["path"]

    body = b""
    while True:
        message = await receive()
        body += message.get("body", b"")
        if not message.get("more_body", False):
            break

    response_body = f"{method} {path}".encode()
    if body:
        response_body += b" " + body

    await send({
        "type": "http.response.start",
        "status": 200,
        "headers": [[b"content-type", b"text/plain"]],
    })
    await send({
        "type": "http.response.body",
        "body": response_body,
    })


async def header_echo_app(scope, receive, send):
    headers = {}
    for name, value in scope.get("headers", []):
        headers[name.decode()] = value.decode()

    body = "\n".join(f"{k}={v}" for k, v in sorted(headers.items()))

    await send({
        "type": "http.response.start",
        "status": 200,
        "headers": [[b"content-type", b"text/plain"]],
    })
    await send({
        "type": "http.response.body",
        "body": body.encode(),
    })


async def error_app(scope, receive, send):
    raise RuntimeError("asgi error")


async def streaming_app(scope, receive, send):
    await send({
        "type": "http.response.start",
        "status": 200,
        "headers": [],
    })
    await send({"type": "http.response.body", "body": b"chunk1"})
    await send({"type": "http.response.body", "body": b"chunk2"})
    await send({"type": "http.response.body", "body": b""})


class TestASGITransport:
    @pytest.mark.asyncio
    async def test_simple_get(self):
        async with AsyncClient(
            async_transport=ASGITransport(simple_app)
        ) as client:
            resp = await client.get("http://testserver/path")
            assert resp.status_code == 200
            assert resp.content == b"GET /path"

    @pytest.mark.asyncio
    async def test_post_with_body(self):
        async with AsyncClient(
            async_transport=ASGITransport(simple_app)
        ) as client:
            resp = await client.post(
                "http://testserver/data",
                content=b"body-data",
            )
            assert b"body-data" in resp.content

    @pytest.mark.asyncio
    async def test_headers_passed(self):
        async with AsyncClient(
            async_transport=ASGITransport(header_echo_app)
        ) as client:
            resp = await client.get(
                "http://testserver/",
                headers={"X-Custom": "test-value"},
            )
            text = resp.text
            assert "x-custom=test-value" in text

    @pytest.mark.asyncio
    async def test_scope_fields(self):
        scope_captured = []

        async def capture_app(scope, receive, send):
            scope_captured.append(scope)
            await send({"type": "http.response.start", "status": 200, "headers": []})
            await send({"type": "http.response.body", "body": b""})

        async with AsyncClient(
            async_transport=ASGITransport(capture_app)
        ) as client:
            await client.get("http://testserver/path?q=1")

        scope = scope_captured[0]
        assert scope["type"] == "http"
        assert scope["method"] == "GET"
        assert scope["path"] == "/path"
        assert scope["scheme"] == "http"
        assert scope["query_string"] == b"q=1"
        assert scope["asgi"]["version"] == "3.0"

    @pytest.mark.asyncio
    async def test_error_app_raises(self):
        async with AsyncClient(
            async_transport=ASGITransport(error_app)
        ) as client:
            with pytest.raises(RuntimeError, match="asgi error"):
                await client.get("http://testserver/")

    @pytest.mark.asyncio
    async def test_error_suppressed(self):
        async with AsyncClient(
            async_transport=ASGITransport(error_app, raise_app_exceptions=False)
        ) as client:
            resp = await client.get("http://testserver/")
            assert resp.status_code == 500

    @pytest.mark.asyncio
    async def test_streaming_response(self):
        async with AsyncClient(
            async_transport=ASGITransport(streaming_app)
        ) as client:
            resp = await client.get("http://testserver/")
            assert resp.status_code == 200

    @pytest.mark.asyncio
    async def test_root_path(self):
        async def root_app(scope, receive, send):
            await send({"type": "http.response.start", "status": 200, "headers": []})
            await send({"type": "http.response.body", "body": scope["root_path"].encode()})

        async with AsyncClient(
            async_transport=ASGITransport(root_app, root_path="/app")
        ) as client:
            resp = await client.get("http://testserver/test")
            assert resp.content == b"/app"

    @pytest.mark.asyncio
    async def test_disconnect_signal(self):
        """After body is consumed, receive() should return http.disconnect."""
        received_messages = []

        async def disconnect_app(scope, receive, send):
            while True:
                msg = await receive()
                received_messages.append(msg["type"])
                if msg["type"] == "http.disconnect":
                    break

            await send({"type": "http.response.start", "status": 200, "headers": []})
            await send({"type": "http.response.body", "body": b"ok"})

        async with AsyncClient(
            async_transport=ASGITransport(disconnect_app)
        ) as client:
            resp = await client.post(
                "http://testserver/",
                content=b"hello",
            )
            assert resp.status_code == 200
            # Should see: http.request (body chunk), then http.disconnect
            assert received_messages[-1] == "http.disconnect"

    @pytest.mark.asyncio
    async def test_large_body_chunking(self):
        """Request bodies larger than 64 KiB are chunked through receive."""
        captured_body = []

        async def capture_app(scope, receive, send):
            while True:
                msg = await receive()
                body = msg.get("body", b"")
                if body:
                    captured_body.append(len(body))
                if not msg.get("more_body", False):
                    break

            await send({"type": "http.response.start", "status": 200, "headers": []})
            await send({"type": "http.response.body", "body": b""})

        large_body = b"x" * 200_000  # ~200 KiB

        async with AsyncClient(
            async_transport=ASGITransport(capture_app)
        ) as client:
            resp = await client.post(
                "http://testserver/",
                content=large_body,
            )
            assert resp.status_code == 200
            # Should have been chunked (64 KiB + 64 KiB + remaining)
            total = sum(captured_body)
            assert total == 200_000
            assert len(captured_body) >= 2

    @pytest.mark.asyncio
    async def test_raw_path_preserved(self):
        """raw_path should preserve the original path bytes."""
        scope_captured = []

        async def capture_app(scope, receive, send):
            scope_captured.append(scope)
            await send({"type": "http.response.start", "status": 200, "headers": []})
            await send({"type": "http.response.body", "body": b""})

        async with AsyncClient(
            async_transport=ASGITransport(capture_app)
        ) as client:
            await client.get("http://testserver/hello%20world")

        scope = scope_captured[0]
        assert scope["raw_path"] == b"/hello%20world"

    @pytest.mark.asyncio
    async def test_scope_preserves_raw_query_and_header_occurrences(self):
        scopes = []

        async def capture_app(scope, receive, send):
            scopes.append(scope)
            await send({"type": "http.response.start", "status": 200, "headers": []})
            await send({"type": "http.response.body", "body": b""})

        async with AsyncClient(async_transport=ASGITransport(capture_app)) as client:
            response = await client.get(
                "http://testserver/hello%20world%3F?q=%2F&x=",
                headers=[(b"X-Obs", b"\x80"), (b"x-obs", b"\xff")],
            )
            assert response.status_code == 200
        scope = scopes[0]
        assert scope["path"] == "/hello world?"
        assert scope["raw_path"] == b"/hello%20world%3F"
        assert scope["query_string"] == b"q=%2F&x="
        assert [value for name, value in scope["headers"] if name == b"x-obs"] == [
            b"\x80", b"\xff",
        ]


class TestASGITransportFidelity:
    @pytest.mark.asyncio
    async def test_duplicate_request_headers_and_scope_metadata(self):
        scope_captured = []

        async def capture_app(scope, receive, send):
            scope_captured.append(scope)
            await send({"type": "http.response.start", "status": 200, "headers": []})
            await send({"type": "http.response.body", "body": b""})

        async with AsyncClient(
            async_transport=ASGITransport(capture_app)
        ) as client:
            await client.get(
                "http://testserver/path?q=1",
                headers=[("X-Dup", "1"), ("X-Dup", "2"), ("x-a", "b")],
            )

        scope = scope_captured[0]
        assert scope["raw_path"] == b"/path"
        assert scope["query_string"] == b"q=1"
        assert scope["server"] == ("testserver", None)
        assert scope["asgi"] == {"version": "3.0"}
        assert scope["headers"] == [
            (b"host", b"testserver"),
            (b"accept", b"*/*"),
            (b"accept-encoding", b"gzip, deflate, br"),
            (b"connection", b"keep-alive"),
            (b"user-agent", b"python-httpx/0.28.1"),
            (b"x-dup", b"1"),
            (b"x-dup", b"2"),
            (b"x-a", b"b"),
        ]

    @pytest.mark.asyncio
    async def test_streaming_async_request_body_frames_and_disconnect(self):
        messages = []

        async def body():
            yield b"one"
            yield b"two"

        async def capture_app(scope, receive, send):
            while True:
                message = await receive()
                messages.append(message)
                if message["type"] == "http.disconnect":
                    break
            await send({"type": "http.response.start", "status": 200, "headers": []})
            await send({"type": "http.response.body", "body": b""})

        async with AsyncClient(
            async_transport=ASGITransport(capture_app)
        ) as client:
            await client.post("http://testserver/", content=body())

        assert messages == [
            {"type": "http.request", "body": b"one", "more_body": True},
            {"type": "http.request", "body": b"two", "more_body": True},
            {"type": "http.request", "body": b"", "more_body": False},
            {"type": "http.disconnect"},
        ]

    @pytest.mark.asyncio
    async def test_response_headers_preserved_and_content_length_not_injected(self):
        async def response_app(scope, receive, send):
            await send(
                {
                    "type": "http.response.start",
                    "status": 200,
                    "headers": [
                        (b"content-type", b"text/plain"),
                        (b"content-type", b"text/html"),
                        (b"x-raw", b"caf\xe9"),
                    ],
                }
            )
            await send({"type": "http.response.body", "body": b"ok"})

        async with AsyncClient(
            async_transport=ASGITransport(response_app)
        ) as client:
            resp = await client.get("http://testserver/")

        assert resp.headers.raw == [
            (b"content-type", b"text/plain"),
            (b"content-type", b"text/html"),
            (b"x-raw", b"caf\xe9"),
        ]
        assert resp.content == b"ok"

    @pytest.mark.asyncio
    async def test_head_response_body_is_suppressed(self):
        async def response_app(scope, receive, send):
            await send(
                {
                    "type": "http.response.start",
                    "status": 200,
                    "headers": [(b"content-length", b"5")],
                }
            )
            await send({"type": "http.response.body", "body": b"hello"})

        async with AsyncClient(
            async_transport=ASGITransport(response_app)
        ) as client:
            resp = await client.head("http://testserver/")

        assert resp.content == b""
        assert resp.headers.raw == [(b"content-length", b"5")]

    @pytest.mark.asyncio
    async def test_custom_port_preserved_in_scope_server(self):
        scope_captured = []

        async def capture_app(scope, receive, send):
            scope_captured.append(scope)
            await send({"type": "http.response.start", "status": 200, "headers": []})
            await send({"type": "http.response.body", "body": b""})

        async with AsyncClient(
            async_transport=ASGITransport(capture_app)
        ) as client:
            await client.get("https://example.com:8443/a%20b?x=y")

        scope = scope_captured[0]
        assert scope["server"] == ("example.com", 8443)
        assert scope["path"] == "/a b"
        assert scope["raw_path"] == b"/a%20b"
        assert scope["query_string"] == b"x=y"
