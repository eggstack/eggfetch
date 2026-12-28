"""URL instance resolution against a base_url and client base_url merging."""

from __future__ import annotations

from eggfetch.compat.httpx import Client, URL
import eggfetch.compat.httpx as httpx1
import eggfetch.compat.httpx2 as httpx2


class TestURLBaseUrl:
    def test_url_instance_without_base_keeps_identity(self):
        url = URL("https://example.com/path")
        assert URL(url) is url

    def test_relative_url_instance_resolves_against_base(self):
        url = URL(URL("users"), base_url=URL("https://api.example.com/v1/"))
        assert str(url) == "https://api.example.com/v1/users"

    def test_absolute_url_instance_bypasses_base(self):
        url = URL(
            URL("https://other.com/x"),
            base_url=URL("https://api.example.com/v1/"),
        )
        assert str(url) == "https://other.com/x"

    def test_empty_url_instance_uses_base(self):
        url = URL(URL(""), base_url=URL("https://api.example.com/v1/"))
        assert str(url) == "https://api.example.com/v1/"


class TestClientBaseUrlWithURLInstance:
    def test_relative_url_instance_resolves(self):
        with Client(base_url="https://api.example.com/v1/") as client:
            request = client.build_request("GET", URL("users"))
        assert str(request.url) == "https://api.example.com/v1/users"

    def test_absolute_url_instance_bypasses_base(self):
        with Client(base_url="https://api.example.com/v1/") as client:
            request = client.build_request("GET", URL("https://other.com/x"))
        assert str(request.url) == "https://other.com/x"

    def test_empty_url_instance_uses_base(self):
        with Client(base_url="https://api.example.com/v1/") as client:
            request = client.build_request("GET", URL(""))
        assert str(request.url) == "https://api.example.com/v1/"


class TestHttpx2BaseUrlWithURLInstance:
    def test_relative_httpx2_url_instance_resolves(self):
        with httpx2.Client(base_url="https://api.example.com/v1/") as client:
            request = client.build_request("GET", httpx2.URL("users"))
        assert isinstance(request.url, httpx2.URL)
        assert str(request.url) == "https://api.example.com/v1/users"

    def test_relative_httpx1_url_instance_resolves(self):
        with httpx2.Client(base_url="https://api.example.com/v1/") as client:
            request = client.build_request("GET", httpx1.URL("users"))
        assert isinstance(request.url, httpx2.URL)
        assert str(request.url) == "https://api.example.com/v1/users"
