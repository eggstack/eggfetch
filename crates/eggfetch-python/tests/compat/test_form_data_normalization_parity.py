"""Form data= normalization parity checks."""

from __future__ import annotations

from eggfetch.compat.httpx import Request


class TestFormDataNormalization:
    def test_mapping_expands_list_values_and_none(self):
        request = Request(
            "POST",
            "http://example.com/form",
            data={"a": [1, 2], "b": None},
        )
        assert request.content == b"a=1&a=2&b="
        assert request.headers["content-length"] == str(len(request.content))
        assert (
            request.headers["content-type"]
            == "application/x-www-form-urlencoded"
        )

    def test_mapping_none_value_becomes_blank(self):
        request = Request(
            "POST",
            "http://example.com/form",
            data={"a": None},
        )
        assert request.content == b"a="

    def test_mapping_booleans_and_tuple_values(self):
        request = Request(
            "POST",
            "http://example.com/form",
            data={"a": True, "b": False, "c": (1, 2)},
        )
        assert request.content == b"a=true&b=false&c=1&c=2"

    def test_list_of_pairs_normalized(self):
        request = Request(
            "POST",
            "http://example.com/form",
            data=[("a", None), ("b", True), ("c", 2)],
        )
        assert request.content == b"a=&b=true&c=2"
        assert (
            request.headers["content-type"]
            == "application/x-www-form-urlencoded"
        )

    def test_raw_bytes_and_str_preserved(self):
        bytes_request = Request(
            "POST", "http://example.com/raw", data=b"raw-bytes"
        )
        assert bytes_request.content == b"raw-bytes"
        assert "content-type" not in bytes_request.headers

        str_request = Request("POST", "http://example.com/raw", data="plain")
        assert str_request.content == b"plain"
        assert "content-type" not in str_request.headers
