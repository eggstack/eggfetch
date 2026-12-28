"""HTTPX-compatible transport protocols for eggfetch."""

from __future__ import annotations

import typing

import eggfetch

from eggfetch.compat.httpx._request import Request
from eggfetch.compat.httpx._response import Response
from eggfetch.compat.httpx._urls import URL
from eggfetch.compat.httpx._headers import Headers
from eggfetch.compat.httpx._timeout import Timeout
from eggfetch.compat.httpx._limits import Limits
from eggfetch.compat.httpx._proxy import Proxy
from eggfetch.compat.httpx._exceptions import (
    CloseError,
    ConnectError,
    ConnectTimeout,
    NetworkError,
    PoolTimeout,
    ProtocolError,
    ProxyError,
    ReadTimeout,
    RequestError,
    TimeoutException,
    TooManyRedirects,
    TransportError,
    UnsupportedProtocol,
    WriteTimeout,
)
from eggfetch.compat.httpx._client import (
    _convert_headers,
    _convert_cookies,
    _convert_params,
    _convert_timeout,
    _convert_limits,
    _convert_proxy,
    _convert_socket_option,
    _map_exception,
    _wrap_response,
    _wrap_streaming_response,
    _validate_transport_options,
    _validate_protocol_options,
)

if typing.TYPE_CHECKING:
    pass


class BaseTransport:
    def handle_request(self, request: Request) -> Response:
        raise NotImplementedError(
            "eggfetch does not support custom transports"
        )

    def close(self) -> None:
        pass

    def __enter__(self) -> BaseTransport:
        return self

    def __exit__(self, *exc) -> None:
        self.close()


class AsyncBaseTransport:
    async def handle_async_request(self, request: Request) -> Response:
        raise NotImplementedError(
            "eggfetch does not support custom transports"
        )

    async def aclose(self) -> None:
        pass

    async def __aenter__(self) -> AsyncBaseTransport:
        return self

    async def __aexit__(self, *exc) -> None:
        await self.aclose()


class HTTPTransport(BaseTransport):
    """Transport backed by eggfetch-core for synchronous requests.

    The transport always returns a stream-backed Response so that the
    higher-level client layer can decide whether to buffer or iterate.

    Supports ``local_address``, ``socket_options``, and ``uds`` for
    advanced direct-transport configuration.
    """

    def __init__(
        self,
        verify: bool = True,
        cert: str | tuple[str, str] | None = None,
        trust_env: bool = True,
        http1: bool = True,
        http2: bool = False,
        limits: Limits = Limits(max_connections=100, max_keepalive_connections=20, keepalive_expiry=5.0),
        proxy: str | Proxy | None = None,
        uds: str | None = None,
        local_address: str | None = None,
        retries: int = 0,
        socket_options: typing.Any | None = None,
    ) -> None:
        _validate_protocol_options(http1, http2)
        _validate_transport_options(
            uds=uds, local_address=local_address, socket_options=socket_options,
        )
        # Convert SSLContext to representable kwargs at construction time.
        from eggfetch.compat.httpx._client import _convert_verify_cert
        self._verify, self._cert, self._trust_env = _convert_verify_cert(
            verify, cert, trust_env
        )
        self._http1 = http1
        self._http2 = http2
        self._proxy = proxy
        if isinstance(limits, Limits):
            self._limits = limits
        elif limits is not None:
            self._limits = Limits(limits)
        else:
            self._limits = Limits(max_connections=100, max_keepalive_connections=20, keepalive_expiry=5.0)
        self._timeout = None
        self._local_address = local_address
        self._retries = retries
        self._socket_options = socket_options
        self._uds = uds
        self._native_client: eggfetch.Client | None = None
        self._is_closed: bool = False

    def _ensure_client(self) -> eggfetch.Client:
        if self._is_closed:
            raise RuntimeError("Transport is closed")
        if self._native_client is None:
            kwargs: dict[str, typing.Any] = {}
            if self._verify is not True:
                kwargs["verify"] = self._verify
            if self._cert is not None:
                kwargs["cert"] = self._cert
            if self._trust_env is not True:
                kwargs["trust_env"] = self._trust_env
            if self._proxy is not None:
                if isinstance(self._proxy, Proxy):
                    kwargs["proxy"] = self._proxy
                else:
                    kwargs["proxy"] = _convert_proxy(self._proxy)
            kwargs["limits"] = _convert_limits(self._limits)
            if self._timeout is not None:
                kwargs["timeout"] = _convert_timeout(self._timeout)
            if self._retries:
                kwargs["retries"] = self._retries
            if self._local_address is not None:
                kwargs["local_address"] = self._local_address
            if self._socket_options is not None:
                converted = [_convert_socket_option(opt) for opt in self._socket_options]
                kwargs["socket_options"] = converted
            if self._uds is not None:
                kwargs["uds"] = self._uds
            kwargs["http1"] = self._http1
            kwargs["http2"] = self._http2
            # Compat opt-in: HTTPX 0.28.1 `NO_PROXY` rules and `socks5://` ->
            # `socks5h://` proxy env semantics.
            kwargs["proxy_env"] = "httpx"
            self._native_client = eggfetch.Client(**kwargs)
        return self._native_client

    def handle_request(self, request: Request) -> Response:
        client = self._ensure_client()
        kwargs: dict[str, typing.Any] = {
            "method": request.method,
            "url": str(request.url),
        }
        if request.headers:
            kwargs["headers"] = _convert_headers(request.headers)
        if isinstance(request.extensions.get("timeout"), dict):
            t = request.extensions["timeout"]
            kwargs["timeout"] = _convert_timeout(Timeout(timeout=None, connect=t.get("connect"), read=t.get("read"), write=t.get("write"), pool=t.get("pool")))
        if request._stream is not None and request._content is None:
            kwargs["content"] = request._stream
        elif request._content is not None:
            kwargs["content"] = request._content
        if request._files is not None:
            kwargs["files"] = request._files
            if request._multipart_data is not None:
                kwargs["data"] = request._multipart_data
        if request.extensions:
            kwargs["extensions"] = request.extensions

        try:
            native_resp = client.stream(**kwargs)
        except Exception as exc:
            raise _map_exception(exc, request) from exc

        return _wrap_streaming_response(native_resp, request)

    def close(self) -> None:
        if self._native_client is not None and not self._is_closed:
            try:
                self._native_client.close()
            except Exception:
                pass
        self._is_closed = True


class AsyncHTTPTransport(AsyncBaseTransport):
    """Transport backed by eggfetch-core for asynchronous requests.

    The transport always returns a stream-backed Response so that the
    higher-level client layer can decide whether to buffer or iterate.

    Supports ``local_address``, ``socket_options``, and ``uds`` for
    advanced direct-transport configuration.
    """

    def __init__(
        self,
        verify: bool = True,
        cert: str | tuple[str, str] | None = None,
        trust_env: bool = True,
        http1: bool = True,
        http2: bool = False,
        limits: Limits = Limits(max_connections=100, max_keepalive_connections=20, keepalive_expiry=5.0),
        proxy: str | Proxy | None = None,
        uds: str | None = None,
        local_address: str | None = None,
        retries: int = 0,
        socket_options: typing.Any | None = None,
    ) -> None:
        _validate_protocol_options(http1, http2)
        _validate_transport_options(
            uds=uds, local_address=local_address, socket_options=socket_options,
        )
        # Convert SSLContext to representable kwargs at construction time.
        from eggfetch.compat.httpx._client import _convert_verify_cert
        self._verify, self._cert, self._trust_env = _convert_verify_cert(
            verify, cert, trust_env
        )
        self._http1 = http1
        self._http2 = http2
        self._proxy = proxy
        if isinstance(limits, Limits):
            self._limits = limits
        elif limits is not None:
            self._limits = Limits(limits)
        else:
            self._limits = Limits(max_connections=100, max_keepalive_connections=20, keepalive_expiry=5.0)
        self._timeout = None
        self._local_address = local_address
        self._retries = retries
        self._socket_options = socket_options
        self._uds = uds
        self._native_client: eggfetch.AsyncClient | None = None
        self._is_closed: bool = False

    def _ensure_client(self) -> eggfetch.AsyncClient:
        if self._is_closed:
            raise RuntimeError("Transport is closed")
        if self._native_client is None:
            kwargs: dict[str, typing.Any] = {}
            if self._verify is not True:
                kwargs["verify"] = self._verify
            if self._cert is not None:
                kwargs["cert"] = self._cert
            if self._trust_env is not True:
                kwargs["trust_env"] = self._trust_env
            kwargs["limits"] = _convert_limits(self._limits)
            if self._timeout is not None:
                kwargs["timeout"] = _convert_timeout(self._timeout)
            if self._proxy is not None:
                if isinstance(self._proxy, Proxy):
                    kwargs["proxy"] = self._proxy
                else:
                    kwargs["proxy"] = _convert_proxy(self._proxy)
            if self._retries:
                kwargs["retries"] = self._retries
            if self._local_address is not None:
                kwargs["local_address"] = self._local_address
            if self._socket_options is not None:
                converted = [_convert_socket_option(opt) for opt in self._socket_options]
                kwargs["socket_options"] = converted
            if self._uds is not None:
                kwargs["uds"] = self._uds
            kwargs["http1"] = self._http1
            kwargs["http2"] = self._http2
            # Compat opt-in: HTTPX 0.28.1 `NO_PROXY` rules and `socks5://` ->
            # `socks5h://` proxy env semantics.
            kwargs["proxy_env"] = "httpx"
            self._native_client = eggfetch.AsyncClient(**kwargs)
        return self._native_client

    async def handle_async_request(self, request: Request) -> Response:
        client = self._ensure_client()
        kwargs: dict[str, typing.Any] = {
            "method": request.method,
            "url": str(request.url),
        }
        if request.headers:
            kwargs["headers"] = _convert_headers(request.headers)
        if isinstance(request.extensions.get("timeout"), dict):
            t = request.extensions["timeout"]
            kwargs["timeout"] = _convert_timeout(Timeout(timeout=None, connect=t.get("connect"), read=t.get("read"), write=t.get("write"), pool=t.get("pool")))
        if request._stream is not None and request._content is None:
            kwargs["content"] = request._stream
        elif request._content is not None:
            kwargs["content"] = request._content
        if request._files is not None:
            kwargs["files"] = request._files
            if request._multipart_data is not None:
                kwargs["data"] = request._multipart_data
        if request.extensions:
            kwargs["extensions"] = request.extensions

        try:
            native_resp = await client.stream(**kwargs)
        except Exception as exc:
            raise _map_exception(exc, request) from exc

        return _wrap_streaming_response(native_resp, request)

    async def aclose(self) -> None:
        if self._native_client is not None and not self._is_closed:
            try:
                await self._native_client.aclose()
            except Exception:
                pass
        self._is_closed = True
