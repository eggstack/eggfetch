"""URL.copy_with HTTPX keyword-argument parity tests."""

import pytest

from eggfetch.compat.httpx import URL, QueryParams
from eggfetch.compat.httpx._exceptions import InvalidURL


@pytest.mark.parametrize(
    ("base", "kwargs", "expected"),
    [
        (
            "https://user:pass@example.com:8443/path?q=1#frag",
            {},
            "https://user:pass@example.com:8443/path?q=1#frag",
        ),
        ("http://example.com/a", {"host": None}, "http:/a"),
        (
            "http://user:pass@example.com:8443/a",
            {"scheme": None},
            "//user:pass@example.com:8443/a",
        ),
        ("http://example.com/a", {"scheme": ""}, "//example.com/a"),
        ("http://example.com/a", {"host": "::1"}, "http://[::1]/a"),
        ("http://example.com/a", {"host": "[::1]"}, "http://[::1]/a"),
        ("http://example.com/a", {"host": ""}, "http:/a"),
        ("http://example.com/a", {"host": "münchen.de"}, "http://xn--mnchen-3ya.de/a"),
        ("http://example.com:8443/a", {"port": 443}, "http://example.com:443/a"),
        ("http://example.com:8443/a", {"port": 80}, "http://example.com/a"),
        ("http://example.com:8443/a", {"port": None}, "http://example.com/a"),
        ("http://example.com/a", {"port": 8080}, "http://example.com:8080/a"),
        (
            "https://user:pass@example.com/a",
            {"username": "jo@x"},
            "https://jo%40x@example.com/a",
        ),
        (
            "https://user:pass@example.com/a",
            {"password": "a b"},
            "https://:a%20b@example.com/a",
        ),
        (
            "https://example.com/a",
            {"username": "jo@x", "password": "a b"},
            "https://jo%40x:a%20b@example.com/a",
        ),
        (
            "https://user:pass@example.com/a",
            {"username": None},
            "https://example.com/a",
        ),
        (
            "https://user:pass@example.com/a",
            {"password": None},
            "https://example.com/a",
        ),
        (
            "https://user:pass@example.com/a",
            {"userinfo": b"a:b"},
            "https://a:b@example.com/a",
        ),
        (
            "https://user:pass@example.com/a",
            {"userinfo": None},
            "https://example.com/a",
        ),
        (
            "http://example.com/a",
            {"netloc": b"evil.test:8080"},
            "http://evil.test:8080/a",
        ),
        ("http://example.com/a", {"netloc": None}, "http:/a"),
        ("https://example.com/a", {"path": "/new path"}, "https://example.com/new%20path"),
        ("https://example.com/a/b", {"path": "/a/../c/./d"}, "https://example.com/c/d"),
        ("https://example.com/a", {"path": None}, "https://example.com"),
        (
            "https://example.com/a?q=1#f",
            {"query": None},
            "https://example.com/a#f",
        ),
        (
            "https://example.com/a?q=1#f",
            {"query": b""},
            "https://example.com/a?#f",
        ),
        (
            "https://example.com/a",
            {"query": b"x=hello world"},
            "https://example.com/a?x=hello%20world",
        ),
        (
            "https://example.com/a?q=1#f",
            {"raw_path": b"/x?new=2"},
            "https://example.com/x?new=2#f",
        ),
        (
            "https://example.com/a?q=1#f",
            {"raw_path": b"/x"},
            "https://example.com/x#f",
        ),
        (
            "https://example.com/a?q=1#f",
            {"raw_path": None},
            "https://example.com#f",
        ),
        (
            "https://example.com/a#f",
            {"fragment": None},
            "https://example.com/a",
        ),
        (
            "https://example.com/a#f",
            {"fragment": ""},
            "https://example.com/a#",
        ),
        (
            "https://example.com/a",
            {"fragment": "x y"},
            "https://example.com/a#x%20y",
        ),
        (
            "https://example.com/a?old=1#f",
            {"params": {"a": "1", "b": [2, 3]}},
            "https://example.com/a?a=1&b=2&b=3#f",
        ),
        (
            "https://example.com/a?old=1#f",
            {"params": {}},
            "https://example.com/a#f",
        ),
        (
            "https://example.com/a?old=1#f",
            {"params": []},
            "https://example.com/a#f",
        ),
        (
            "https://example.com/a?old=1#f",
            {"params": None},
            "https://example.com/a#f",
        ),
        (
            "https://example.com/a?old=1",
            {"params": QueryParams({"x": "y"})},
            "https://example.com/a?x=y",
        ),
        (
            "https://example.com/a",
            {
                "username": "a b",
                "password": "c d",
                "path": "/p q",
                "query": b"a=b c",
                "fragment": "f g",
            },
            "https://a%20b:c%20d@example.com/p%20q?a=b%20c#f%20g",
        ),
        ("", {"host": "example.com"}, "//example.com"),
        ("https://example.com/a?", {}, "https://example.com/a?"),
        ("https://example.com/a#", {}, "https://example.com/a#"),
        ("https://example.com/a?#", {}, "https://example.com/a?#"),
        (
            "https://example.com/a?",
            {"query": None},
            "https://example.com/a",
        ),
        (
            "https://example.com/a?",
            {"query": b""},
            "https://example.com/a?",
        ),
        (
            "https://example.com/a#",
            {"fragment": None},
            "https://example.com/a",
        ),
        ("https://user:@example.com/a", {}, "https://user:@example.com/a"),
    ],
)
def test_copy_with_string_parity(base, kwargs, expected):
    assert str(URL(base).copy_with(**kwargs)) == expected


def test_copy_with_component_properties():
    base = URL("https://user:pass@example.com:8443/path?q=1#frag")
    copied = base.copy_with(
        username="jo@x",
        password="a b",
        host="münchen.de",
        port=8080,
        path="/p q",
        query=b"a=b c",
        fragment="f g",
    )
    assert copied.username == "jo@x"
    assert copied.password == "a b"
    assert copied.userinfo == b"jo%40x:a%20b"
    assert copied.host == "münchen.de"
    assert copied.raw_host == b"xn--mnchen-3ya.de"
    assert copied.port == 8080
    assert copied.netloc == b"xn--mnchen-3ya.de:8080"
    assert copied.path == "/p q"
    assert copied.query == b"a=b%20c"
    assert copied.raw_path == b"/p%20q?a=b%20c"
    assert copied.fragment == "f g"


def test_copy_with_ipv6_and_empty_query_fragment():
    copied = URL("http://example.com/a?#").copy_with(host="::1")
    assert copied.host == "::1"
    assert copied.raw_host == b"::1"
    assert copied.netloc == b"[::1]"
    assert copied.raw_path == b"/a?"
    assert str(copied) == "http://[::1]/a?#"


def test_copy_with_empty_host_keeps_facade_none():
    copied = URL("http://example.com/a").copy_with(host=None)
    assert copied.host is None
    assert copied.raw_host is None
    assert copied.netloc == b""
    assert str(copied) == "http:/a"


def test_copy_with_returns_new_object_and_canonicalizes():
    url = URL("https://example.com/a b")
    copied = url.copy_with()
    assert copied is not url
    assert str(copied) == "https://example.com/a%20b"


def test_url_constructor_accepts_same_kwargs():
    assert str(URL("http://example.com/a", host="::1")) == "http://[::1]/a"
    assert str(URL("https://example.com/a?q=1", params={})) == "https://example.com/a"


def test_copy_with_invalid_path_raises():
    with pytest.raises(
        InvalidURL, match="For absolute URLs, path must be empty or begin with '/'"
    ):
        URL("https://example.com/a").copy_with(path="new")


def test_copy_with_netloc_ipv6_matches_oracle_port_error():
    with pytest.raises(InvalidURL, match=r"Invalid port: ':1\]:8080'"):
        URL("http://example.com/a").copy_with(netloc=b"[::1]:8080")


@pytest.mark.parametrize(
    ("kwargs", "message"),
    [
        ({"host": b"x"}, "Argument 'host' must be str but got bytes"),
        ({"port": "80"}, "Argument 'port' must be int but got str"),
        ({"query": "x"}, "Argument 'query' must be bytes but got str"),
        ({"raw_path": "/x"}, "Argument 'raw_path' must be bytes but got str"),
        ({"fragment": b"x"}, "Argument 'fragment' must be str but got bytes"),
        ({"bogus": 1}, "'bogus' is an invalid keyword argument for URL()"),
        ({"path": 1}, "Argument 'path' must be str but got int"),
    ],
)
def test_copy_with_type_errors(kwargs, message):
    with pytest.raises(TypeError) as excinfo:
        URL("https://example.com/a").copy_with(**kwargs)
    assert str(excinfo.value) == message


def test_httpx2_copy_with_returns_httpx2_url():
    from eggfetch.compat import httpx2

    url = httpx2.URL("https://example.com/a?q=1")
    copied = url.copy_with(host="::1", fragment="f")
    assert isinstance(copied, httpx2.URL)
    assert str(copied) == "https://[::1]/a?q=1#f"
    assert copied.origin == httpx2.Origin("https://[::1]")
