"""ASGI transport for testing ASGI applications with the HTTPX-compatible client."""

from __future__ import annotations

import asyncio
import concurrent.futures
import typing
from typing import Any, Callable

from eggfetch.compat.httpx._request import Request
from eggfetch.compat.httpx._response import Response
from eggfetch.compat.httpx._transports import AsyncBaseTransport

if typing.TYPE_CHECKING:
    pass

_CHUNK_SIZE = 65_536


class ASGITransport(AsyncBaseTransport):
    """Transport for making requests to an ASGI application.

    Usage::

        async def app(scope, receive, send):
            ...

        async with AsyncClient(transport=ASGITransport(app)) as client:
            response = await client.get("http://testserver/")
    """

    def __init__(
        self,
        app: Callable,
        raise_app_exceptions: bool = True,
        root_path: str = "",
        client: tuple[str, int] | None = ("127.0.0.1", 123),
    ) -> None:
        self._app = app
        self._raise_app_exceptions = raise_app_exceptions
        self._root_path = root_path
        self._client = client

    async def handle_async_request(self, request: Request) -> Response:
        """Convert HTTPX request to ASGI scope/receive/send and call the app."""
        scope = self._build_scope(request)

        status_code = 200
        headers: list[Any] = []
        body_parts: list[bytes] = []

        content = request._content
        stream = request._stream if content is None else None
        stream_iter = None
        stream_is_async = False
        if stream is not None:
            if hasattr(stream, "__aiter__"):
                stream_iter = stream.__aiter__()
                stream_is_async = True
            else:
                stream_iter = iter(stream)

        content_offset = 0
        terminal_sent = False

        async def receive() -> dict:
            nonlocal content_offset, terminal_sent
            if terminal_sent:
                return {"type": "http.disconnect"}
            if content is not None:
                if content_offset < len(content):
                    chunk = content[content_offset : content_offset + _CHUNK_SIZE]
                    content_offset += len(chunk)
                    return {
                        "type": "http.request",
                        "body": chunk,
                        "more_body": True,
                    }
                terminal_sent = True
                return {"type": "http.request", "body": b"", "more_body": False}
            if stream_iter is not None:
                try:
                    if stream_is_async:
                        chunk = await stream_iter.__anext__()
                    else:
                        chunk = next(stream_iter)
                except (StopAsyncIteration, StopIteration):
                    terminal_sent = True
                    return {"type": "http.request", "body": b"", "more_body": False}
                if isinstance(chunk, str):
                    chunk = chunk.encode("utf-8")
                elif isinstance(chunk, (bytearray, memoryview)):
                    chunk = bytes(chunk)
                return {"type": "http.request", "body": chunk, "more_body": True}
            terminal_sent = True
            return {"type": "http.request", "body": b"", "more_body": False}

        async def send(message: dict) -> None:
            nonlocal status_code, headers
            if message["type"] == "http.response.start":
                status_code = message["status"]
                headers = list(message.get("headers", []))
            elif message["type"] == "http.response.body":
                body_chunk = message.get("body", b"")
                if body_chunk and request.method != "HEAD":
                    body_parts.append(body_chunk)

        try:
            await self._app(scope, receive, send)
        except Exception:
            if self._raise_app_exceptions:
                raise
            return Response(500, content=b"Internal Server Error")

        body_bytes = b"".join(body_parts)
        app_has_content_length = any(
            (name.lower() if isinstance(name, bytes) else str(name).lower())
            in ("content-length", b"content-length")
            for name, _value in headers
        )

        response = Response(
            status_code,
            headers=headers,
            content=body_bytes,
        )
        if not app_has_content_length:
            response.headers.pop("content-length", None)
        return response

    def handle_request(self, request: Request) -> Response:
        """Sync variant — runs async app in an event loop."""
        try:
            loop = asyncio.get_running_loop()
        except RuntimeError:
            loop = None

        if loop is not None and loop.is_running():
            with concurrent.futures.ThreadPoolExecutor() as pool:
                future = pool.submit(
                    asyncio.run, self.handle_async_request(request)
                )
                return future.result(timeout=30)
        else:
            return asyncio.run(self.handle_async_request(request))

    def _build_scope(self, request: Request) -> dict:
        """Build an ASGI HTTP scope from an HTTPX Request."""
        url = request.url

        scheme = url.scheme or "http"
        host = url.host or "localhost"
        port = url.port
        path = url.path or "/"

        query_string = url.query or b""
        if isinstance(query_string, str):
            query_string = query_string.encode()

        headers = [(name.lower(), value) for name, value in request.headers.raw]

        # URL.path is decoded for the ASGI path field. The already encoded
        # request-target supplies raw_path, without its separate query.
        raw_path = url.raw_path.split(b"?", 1)[0]

        scope: dict[str, Any] = {
            "type": "http",
            "asgi": {"version": "3.0"},
            "http_version": "1.1",
            "method": request.method,
            "scheme": scheme,
            "path": path,
            "raw_path": raw_path,
            "root_path": self._root_path,
            "query_string": query_string,
            "headers": headers,
            "server": (host, port),
            "client": tuple(self._client) if self._client else None,
            "extensions": {},
        }

        return scope

    async def aclose(self) -> None:
        pass

    async def __aenter__(self) -> ASGITransport:
        return self

    async def __aexit__(self, *args: typing.Any) -> None:
        await self.aclose()
