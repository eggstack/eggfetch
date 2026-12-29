"""WSGI transport for testing WSGI applications with the HTTPX-compatible client."""

from __future__ import annotations

import io
import sys
import typing
from typing import Callable

from eggfetch.compat.httpx._request import Request
from eggfetch.compat.httpx._response import Response
from eggfetch.compat.httpx._transports import BaseTransport

if typing.TYPE_CHECKING:
    pass


class WSGITransport(BaseTransport):
    """Transport for making requests to a WSGI application.

    Wrap a WSGI callable (``environ, start_response`` -> body iterable), e.g.
    ``Client(transport=WSGITransport(app)).get("http://testserver/")``.
    """

    def __init__(
        self,
        app: Callable,
        raise_app_exceptions: bool = True,
        script_name: str = "",
        remote_addr: str = "127.0.0.1",
        wsgi_errors=None,
    ) -> None:
        self._app = app
        self._raise_app_exceptions = raise_app_exceptions
        self._script_name = script_name
        self._remote_addr = remote_addr
        self._wsgi_errors = wsgi_errors

    def handle_request(self, request: Request) -> Response:
        """Convert HTTPX request to WSGI environ and call the app."""
        request.read()
        environ = self._build_environ(request)

        status: str | None = None
        response_headers: list[tuple[str, str]] = []
        exc_info_stored: tuple | None = None

        def start_response(
            wsgi_status: str,
            wsgi_headers: list[tuple[str, str]],
            exc_info: tuple | None = None,
        ) -> Callable[[bytes], typing.Any]:
            nonlocal status, exc_info_stored
            status = wsgi_status
            response_headers.clear()
            response_headers.extend(wsgi_headers)
            if exc_info is not None:
                exc_info_stored = exc_info
            return lambda _data: None

        app_iter = None
        body = b""

        try:
            app_iter = self._app(environ, start_response)
            parts: list[bytes] = []
            for part in app_iter:
                if isinstance(part, str):
                    part = part.encode("utf-8")
                parts.append(part)
            body = b"".join(parts)
        except Exception:
            if self._raise_app_exceptions:
                raise
            status = "500 Internal Server Error"
            response_headers = [("Content-Type", "text/plain")]
            body = b"Internal Server Error"
        finally:
            if app_iter is not None and hasattr(app_iter, "close"):
                try:
                    app_iter.close()
                except Exception:
                    pass

        if exc_info_stored is not None and self._raise_app_exceptions:
            exc_type, exc_value, _tb = exc_info_stored
            if exc_value is not None:
                raise exc_value

        if status is None:
            status = "500 Internal Server Error"

        status_code = int(status.split(" ", 1)[0])
        app_has_content_length = any(
            (name.lower() if isinstance(name, bytes) else str(name).lower())
            in ("content-length", b"content-length")
            for name, _value in response_headers
        )

        response = Response(
            status_code,
            headers=response_headers,
            content=body,
        )
        if not app_has_content_length:
            response.headers.pop("content-length", None)
        return response

    def _build_environ(self, request: Request) -> dict:
        """Build a WSGI environ dict from an HTTPX Request."""
        url = request.url

        scheme = url.scheme or "http"
        host = url.host or "localhost"
        port = url.port
        path = url.path or "/"

        query = ""
        if url.query:
            q = url.query
            query = q.decode("ascii") if isinstance(q, bytes) else str(q)

        server_port = port or (443 if scheme == "https" else 80)

        environ: dict = {
            "REQUEST_METHOD": request.method,
            "SCRIPT_NAME": self._script_name,
            "PATH_INFO": path,
            "QUERY_STRING": query,
            "SERVER_NAME": host,
            "SERVER_PORT": str(server_port),
            "SERVER_PROTOCOL": "HTTP/1.1",
            "wsgi.version": (1, 0),
            "wsgi.url_scheme": scheme,
            "wsgi.input": io.BytesIO(request.content),
            "wsgi.errors": self._wsgi_errors or sys.stderr,
            "wsgi.multithread": True,
            "wsgi.multiprocess": False,
            "wsgi.run_once": False,
            "REMOTE_ADDR": self._remote_addr,
        }

        for header_key, header_value in request.headers.raw:
            key = header_key.decode("ascii").upper().replace("-", "_")
            if key not in ("CONTENT_TYPE", "CONTENT_LENGTH"):
                key = "HTTP_" + key
            environ[key] = header_value.decode("ascii")

        return environ

    def close(self) -> None:
        pass

    def __enter__(self) -> WSGITransport:
        return self

    def __exit__(self, *args: typing.Any) -> None:
        self.close()
