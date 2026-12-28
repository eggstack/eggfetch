"""IPv6 URL display and Host header parity checks."""

from __future__ import annotations

from eggfetch.compat.httpx import Client, MockTransport, Request, Response, URL


class TestIPv6URLDisplay:
    def test_default_port_omitted_from_str_and_netloc(self):
        url = URL("http://[::1]:80/foo")
        assert str(url) == "http://[::1]/foo"
        assert url.netloc == b"[::1]"
        assert url.host == "::1"
        assert url.raw_host == b"::1"

    def test_non_default_port_preserved(self):
        url = URL("https://[::1]:8443/foo")
        assert str(url) == "https://[::1]:8443/foo"
        assert url.netloc == b"[::1]:8443"
        assert url.host == "::1"
        assert url.raw_host == b"::1"

    def test_userinfo_excluded_from_netloc(self):
        url = URL("http://user:pass@[::1]:8080/foo")
        assert str(url) == "http://user:pass@[::1]:8080/foo"
        assert url.netloc == b"[::1]:8080"


class TestIPv6HostHeader:
    def test_initial_host_brackets_ipv6(self):
        request = Request("GET", "http://[::1]/path")
        assert request.headers["host"] == "[::1]"

    def test_initial_host_keeps_non_default_port(self):
        request = Request("GET", "http://[::1]:8080/path")
        assert request.headers["host"] == "[::1]:8080"

    def test_initial_host_omits_default_port(self):
        request = Request("GET", "http://[::1]:80/path")
        assert request.headers["host"] == "[::1]"

    def test_redirect_host_uses_ipv6_netloc(self):
        seen: list[Request] = []

        def handler(request: Request) -> Response:
            seen.append(request)
            if len(seen) == 1:
                return Response(
                    302,
                    headers={"Location": "http://[::1]:8080/next"},
                    request=request,
                )
            return Response(200, content=b"ok", request=request)

        with Client(
            transport=MockTransport(handler),
            follow_redirects=True,
            trust_env=False,
        ) as client:
            response = client.get("http://example.com/start")

        assert response.status_code == 200
        assert str(seen[1].url) == "http://[::1]:8080/next"
        assert seen[1].headers["host"] == "[::1]:8080"

    def test_malformed_location_inherits_bracketed_ipv6_netloc(self):
        seen: list[Request] = []

        def handler(request: Request) -> Response:
            seen.append(request)
            if len(seen) == 1:
                return Response(
                    302,
                    headers={"Location": "http:///next"},
                    request=request,
                )
            return Response(200, content=b"ok", request=request)

        with Client(
            transport=MockTransport(handler),
            follow_redirects=True,
            trust_env=False,
        ) as client:
            response = client.get("http://[::1]:8080/start")

        assert response.status_code == 200
        assert str(seen[1].url) == "http://[::1]:8080/next"
        assert seen[1].headers["host"] == "[::1]:8080"
