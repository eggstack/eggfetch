"""Proxy(auth/headers/ssl_context) propagation through compat transports."""

from __future__ import annotations

import ssl
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from eggfetch.compat.httpx import (
    AsyncHTTPTransport,
    HTTPTransport,
    Proxy,
    Request,
)
from native_fixtures import (
    local_http_server,
    local_proxy_server,
    local_tls_proxy_server,
)


class TestSyncTransportProxyExtras:
    def test_proxy_auth_and_headers_reach_proxy(self):
        with local_http_server() as (backend_host, backend_port):
            with local_proxy_server(
                backend=(backend_host, backend_port)
            ) as (proxy_host, proxy_port, handler):
                transport = HTTPTransport(
                    proxy=Proxy(
                        f"http://{proxy_host}:{proxy_port}",
                        auth=("user", "pass"),
                        headers={"X-Proxy-Test": "transport-sync"},
                    ),
                    trust_env=False,
                )
                request = Request(
                    "GET", f"http://{backend_host}:{backend_port}/health"
                )
                response = transport.handle_request(request)
                response.read()
                transport.close()

                assert response.status_code == 200
                recorded = handler.recorded_requests[0]["headers"]
                assert recorded["x-proxy-test"] == "transport-sync"
                assert recorded["proxy-authorization"].startswith("Basic ")

    def test_proxy_ssl_context_reaches_proxy(self):
        with local_http_server() as (backend_host, backend_port):
            with local_tls_proxy_server(
                backend=(backend_host, backend_port)
            ) as (proxy_host, proxy_port, handler, (server_cert, ca_cert)):
                proxy_ssl = ssl.create_default_context(
                    cafile=ca_cert or server_cert
                )
                transport = HTTPTransport(
                    proxy=Proxy(
                        f"https://{proxy_host}:{proxy_port}",
                        ssl_context=proxy_ssl,
                        headers={"X-Proxy-Test": "tls-proxy"},
                    ),
                    trust_env=False,
                )
                request = Request(
                    "GET", f"http://{backend_host}:{backend_port}/health"
                )
                response = transport.handle_request(request)
                response.read()
                transport.close()

                assert response.status_code == 200
                recorded = handler.recorded_requests[0]["headers"]
                assert recorded["x-proxy-test"] == "tls-proxy"


class TestAsyncTransportProxyExtras:
    @pytest.mark.asyncio
    async def test_proxy_auth_and_headers_reach_proxy(self):
        with local_http_server() as (backend_host, backend_port):
            with local_proxy_server(
                backend=(backend_host, backend_port)
            ) as (proxy_host, proxy_port, handler):
                transport = AsyncHTTPTransport(
                    proxy=Proxy(
                        f"http://{proxy_host}:{proxy_port}",
                        auth=("user", "pass"),
                        headers={"X-Proxy-Test": "transport-async"},
                    ),
                    trust_env=False,
                )
                request = Request(
                    "GET", f"http://{backend_host}:{backend_port}/health"
                )
                response = await transport.handle_async_request(request)
                await response.aread()
                await transport.aclose()

                assert response.status_code == 200
                recorded = handler.recorded_requests[0]["headers"]
                assert recorded["x-proxy-test"] == "transport-async"
                assert recorded["proxy-authorization"].startswith("Basic ")

    @pytest.mark.asyncio
    async def test_proxy_ssl_context_reaches_proxy(self):
        with local_http_server() as (backend_host, backend_port):
            with local_tls_proxy_server(
                backend=(backend_host, backend_port)
            ) as (proxy_host, proxy_port, handler, (server_cert, ca_cert)):
                proxy_ssl = ssl.create_default_context(
                    cafile=ca_cert or server_cert
                )
                transport = AsyncHTTPTransport(
                    proxy=Proxy(
                        f"https://{proxy_host}:{proxy_port}",
                        ssl_context=proxy_ssl,
                        headers={"X-Proxy-Test": "tls-proxy-async"},
                    ),
                    trust_env=False,
                )
                request = Request(
                    "GET", f"http://{backend_host}:{backend_port}/health"
                )
                response = await transport.handle_async_request(request)
                await response.aread()
                await transport.aclose()

                assert response.status_code == 200
                recorded = handler.recorded_requests[0]["headers"]
                assert recorded["x-proxy-test"] == "tls-proxy-async"
