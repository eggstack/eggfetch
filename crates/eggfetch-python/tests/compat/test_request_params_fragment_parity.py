"""Request params empty/fragment semantics parity tests."""

import pytest

from eggfetch.compat.httpx import QueryParams, Request, URL


@pytest.mark.parametrize(
    ("url", "params", "expected"),
    [
        (
            "https://example.test/path?existing=1#frag",
            None,
            "https://example.test/path?existing=1#frag",
        ),
        (
            "https://example.test/path?existing=1#frag",
            {},
            "https://example.test/path#frag",
        ),
        (
            "https://example.test/path?existing=1#frag",
            [],
            "https://example.test/path#frag",
        ),
        (
            "https://example.test/path?existing=1#frag",
            QueryParams(),
            "https://example.test/path#frag",
        ),
        (
            "https://example.test/path?existing=1#frag",
            {"b": "2"},
            "https://example.test/path?b=2#frag",
        ),
        (
            "https://example.test/path?existing=1",
            {"a": [1, 2], "b": None},
            "https://example.test/path?a=1&a=2&b=",
        ),
        (
            "https://example.test/path?#frag",
            None,
            "https://example.test/path?#frag",
        ),
        (
            "https://example.test/path?#frag",
            {},
            "https://example.test/path#frag",
        ),
    ],
)
def test_request_params_fragment_and_empty_semantics(url, params, expected):
    request = Request("GET", url, params=params)
    assert str(request.url) == expected


def test_request_params_with_url_instance():
    base = URL("https://example.test/path?existing=1#frag")
    assert str(Request("GET", base, params=None).url) == (
        "https://example.test/path?existing=1#frag"
    )
    assert str(Request("GET", base, params={}).url) == "https://example.test/path#frag"
    assert str(Request("GET", base, params={"a": "1"}).url) == (
        "https://example.test/path?a=1#frag"
    )


def test_request_params_property_preserves_queryparams():
    params = QueryParams([("q", "egg"), ("lang", "python")])
    request = Request("GET", "https://example.test/search", params=params)
    assert request.params is params
    assert request.url.params.get("q") == "egg"
    assert request.url.params.get("lang") == "python"


@pytest.mark.parametrize("profiles", ["httpx", "httpx2"])
@pytest.mark.parametrize("async_client", [False, True])
@pytest.mark.parametrize("defaults", [None, {}, {"x": "default"}])
@pytest.mark.parametrize("params", [None, {}, [], {"a": "1"}])
def test_client_build_request_query_presence_matches_reference(
    profiles, async_client, defaults, params
):
    import asyncio
    import importlib

    reference = importlib.import_module(profiles)
    candidate = importlib.import_module("eggfetch.compat." + profiles)
    url = "https://example.test/path?old=1#frag"
    name = "AsyncClient" if async_client else "Client"

    if async_client:
        async def compare():
            async with getattr(reference, name)(params=defaults, trust_env=False) as ref:
                async with getattr(candidate, name)(params=defaults, trust_env=False) as cand:
                    assert str(cand.build_request("GET", url, params=params).url) == str(
                        ref.build_request("GET", url, params=params).url
                    )
        asyncio.run(compare())
    else:
        with getattr(reference, name)(params=defaults, trust_env=False) as ref:
            with getattr(candidate, name)(params=defaults, trust_env=False) as cand:
                assert str(cand.build_request("GET", url, params=params).url) == str(
                    ref.build_request("GET", url, params=params).url
                )
