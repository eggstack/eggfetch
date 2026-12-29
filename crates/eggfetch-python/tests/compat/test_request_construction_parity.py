"""Request URL and body construction parity tests."""

import json

import pytest

from eggfetch.compat.httpx import Request, QueryParams, URL


class TestParamsAppliedToUrl:
    """Apply params to the Request URL."""

    def test_simple_params_in_url(self):
        req = Request("GET", "https://example.test/path", params=[("a", "1")])
        assert "a=1" in str(req.url)

    def test_repeated_query_values_preserved(self):
        req = Request(
            "GET",
            "https://example.test/path",
            params=[("a", "1"), ("a", "2"), ("a", "3")],
        )
        url_str = str(req.url)
        assert url_str.count("a=1") == 1
        assert url_str.count("a=2") == 1
        assert url_str.count("a=3") == 1

    def test_existing_query_replaced_by_params(self):
        req = Request(
            "GET",
            "https://example.test/path?existing=1",
            params=[("a", "1"), ("a", "2")],
        )
        url_str = str(req.url)
        assert "existing" not in url_str
        assert "a=1" in url_str
        assert "a=2" in url_str

    def test_params_empty_no_change(self):
        req = Request("GET", "https://example.test/path?existing=1")
        assert "existing=1" in str(req.url)

    def test_params_object_in_url(self):
        qp = QueryParams([("q", "test"), ("page", "2")])
        req = Request("GET", "https://example.test/search", params=qp)
        url_str = str(req.url)
        assert "q=test" in url_str
        assert "page=2" in url_str

    def test_params_query_params_matches_url(self):
        req = Request(
            "GET",
            "https://example.test/search",
            params=[("q", "egg"), ("lang", "python")],
        )
        url_params = req.url.params
        assert url_params.get("q") == "egg"
        assert url_params.get("lang") == "python"


class TestBodySourceExclusion:
    """Replace body-source mutual exclusion with HTTPX encoding rules."""

    def test_data_plus_files_valid(self):
        req = Request(
            "POST",
            "https://example.test/upload",
            data={"field": "value"},
            files={"file": b"content"},
        )
        assert req._files == {"file": b"content"}
        assert req._multipart_data == {"field": "value"}

    def test_content_exclusive_with_data(self):
        with pytest.raises(ValueError, match="mutually exclusive"):
            Request("POST", "https://example.test", content=b"x", data={"k": "v"})

    def test_content_exclusive_with_files(self):
        with pytest.raises(ValueError, match="mutually exclusive"):
            Request("POST", "https://example.test", content=b"x", files={"f": b"d"})

    def test_content_exclusive_with_json(self):
        with pytest.raises(ValueError, match="mutually exclusive"):
            Request("POST", "https://example.test", content=b"x", json={"k": "v"})

    def test_json_exclusive_with_data(self):
        with pytest.raises(ValueError, match="mutually exclusive"):
            Request("POST", "https://example.test", json={"k": "v"}, data={"a": "b"})

    def test_json_exclusive_with_files(self):
        with pytest.raises(ValueError, match="mutually exclusive"):
            Request("POST", "https://example.test", json={"k": "v"}, files={"f": b"d"})

    def test_stream_exclusive_with_content(self):
        with pytest.raises(ValueError, match="mutually exclusive"):
            Request("POST", "https://example.test", stream=iter([b"x"]), content=b"y")

    def test_stream_exclusive_with_json(self):
        with pytest.raises(ValueError, match="mutually exclusive"):
            Request("POST", "https://example.test", stream=iter([b"x"]), json={"k": "v"})

    def test_stream_exclusive_with_data(self):
        with pytest.raises(ValueError, match="mutually exclusive"):
            Request("POST", "https://example.test", stream=iter([b"x"]), data={"a": "b"})

    def test_stream_exclusive_with_files(self):
        with pytest.raises(ValueError, match="mutually exclusive"):
            Request("POST", "https://example.test", stream=iter([b"x"]), files={"f": b"d"})


class TestJsonSerialization:
    """Use HTTPX-compatible JSON serialization."""

    def test_compact_json_no_spaces(self):
        req = Request("POST", "https://example.test", json={"key": "value"})
        assert req.content == b'{"key":"value"}'

    def test_json_unicode(self):
        req = Request("POST", "https://example.test", json={"text": "héllo"})
        assert req.content == '{"text":"héllo"}'.encode("utf-8")

    def test_json_nested(self):
        data = {"a": {"b": [1, 2, 3]}, "c": True, "d": None}
        req = Request("POST", "https://example.test", json=data)
        expected = json.dumps(data, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
        assert req.content == expected

    def test_json_content_type(self):
        req = Request("POST", "https://example.test", json={"k": "v"})
        assert req.headers["content-type"] == "application/json"

    def test_json_content_length(self):
        req = Request("POST", "https://example.test", json={"k": "v"})
        assert req.headers["content-length"] == str(len(req.content))

    def test_json_custom_content_type_not_overwritten(self):
        req = Request(
            "POST",
            "https://example.test",
            json={"k": "v"},
            headers={"Content-Type": "application/custom"},
        )
        assert req.headers["content-type"] == "application/custom"


class TestMultipartForm:
    """Preserve multipart form and file metadata."""

    def test_files_only(self):
        req = Request(
            "POST",
            "https://example.test/upload",
            files={"file": b"content"},
        )
        assert req._files == {"file": b"content"}

    def test_files_tuple_two(self):
        req = Request(
            "POST",
            "https://example.test/upload",
            files=[("file", b"content")],
        )
        assert req._files == [("file", b"content")]

    def test_files_tuple_three(self):
        req = Request(
            "POST",
            "https://example.test/upload",
            files=[("file", b"content", "text/plain")],
        )
        assert req._files == [("file", b"content", "text/plain")]

    def test_files_tuple_four(self):
        req = Request(
            "POST",
            "https://example.test/upload",
            files=[("file", b"content", "text/plain", {"X-Custom": "yes"})],
        )
        assert req._files == [("file", b"content", "text/plain", {"X-Custom": "yes"})]

    def test_data_plus_files_multipart(self):
        req = Request(
            "POST",
            "https://example.test/upload",
            data={"field": "value"},
            files={"file": b"content"},
        )
        body = Request._encode_files(req._files, data=req._multipart_data)
        assert b"field" in body
        assert b"file" in body
        assert b"value" in body
        assert b"content" in body

    def test_repeated_file_fields(self):
        files = [("files", b"one"), ("files", b"two")]
        body = Request._encode_files(files)
        assert body.count(b"files") >= 2

    def test_large_streaming_file_not_eagerly_buffered(self):
        """Request construction with a file-like should not eagerly read the file."""

        class FakeFile:
            def __init__(self):
                self.read_called = False

            def read(self, n=-1):
                self.read_called = True
                return b"data"

            def __iter__(self):
                return iter([b"data"])

        f = FakeFile()
        req = Request("POST", "https://example.test/upload", content=f)
        assert not f.read_called

class TestRequestStreamingAndHeadersParity:
    def test_iterable_content_uses_chunked_iterator_stream(self):
        from eggfetch.compat.httpx._stream import IteratorByteStream

        req = Request("POST", "https://example.test/upload", content=iter([b"a", b"b"]))
        assert req.headers["transfer-encoding"] == "chunked"
        assert isinstance(req.stream, IteratorByteStream)
        assert req.read() == b"ab"
        assert req.read() == b"ab"

    def test_filelike_content_uses_peeked_length_without_reading(self):
        import io

        from eggfetch.compat.httpx._stream import IteratorByteStream

        f = io.BytesIO(b"abcdef")
        req = Request("POST", "https://example.test/upload", content=f)
        assert req.headers["content-length"] == "6"
        assert isinstance(req.stream, IteratorByteStream)
        assert f.tell() == 0
        assert req.read() == b"abcdef"

    def test_async_iterable_content_uses_chunked_async_stream(self):
        import asyncio

        from eggfetch.compat.httpx._stream import AsyncIteratorByteStream

        async def body():
            yield b"a"
            yield b"b"

        req = Request("POST", "https://example.test/upload", content=body())
        assert req.headers["transfer-encoding"] == "chunked"
        assert isinstance(req.stream, AsyncIteratorByteStream)
        assert asyncio.run(req.aread()) == b"ab"

    def test_explicit_stream_has_no_auto_headers(self):
        req = Request(
            "POST",
            "https://example.test/upload",
            stream=iter([b"x"]),
        )
        assert req.headers.raw == []

    def test_request_copies_headers_and_extensions(self):
        headers = {"x-a": "1"}
        extensions = {"trace": "t"}
        req = Request(
            "GET",
            "https://example.test/",
            headers=headers,
            extensions=extensions,
        )
        headers["x-a"] = "changed"
        extensions["trace"] = "changed"
        assert req.headers["x-a"] == "1"
        assert req.extensions == {"trace": "t"}

    def test_request_cookie_header_is_set_at_construction(self):
        req = Request("GET", "https://example.test/", cookies={"a": "1"})
        assert req.headers["cookie"] == "a=1"

    def test_request_attribute_setters(self):
        req = Request(
            "GET",
            "https://example.test/",
            stream=iter([b"old"]),
        )
        req.method = "post"
        req.headers = {"x-test": "yes"}
        req.extensions = {"trace": "t"}
        req.stream = iter([b"body"])
        assert req.method == "post"
        assert req.headers["x-test"] == "yes"
        assert req.extensions == {"trace": "t"}
        assert req.read() == b"body"

    def test_empty_data_mapping_does_not_add_content_type(self):
        req = Request("POST", "https://example.test/", data={})
        assert req.headers.raw == [
            (b"Host", b"example.test"),
            (b"Content-Length", b"0"),
        ]
        non_empty = Request("POST", "https://example.test/", data={"a": "1"})
        assert non_empty.headers["content-type"] == "application/x-www-form-urlencoded"

    def test_json_rejects_nan(self):
        with pytest.raises(ValueError):
            Request(
                "POST",
                "https://example.test/",
                json={"a": float("nan")},
            )

    def test_default_headers_preserve_httpx_casing(self):
        req = Request(
            "POST",
            "https://example.test/",
            json={"a": 1},
        )
        assert req.headers.raw == [
            (b"Host", b"example.test"),
            (b"Content-Length", b"7"),
            (b"Content-Type", b"application/json"),
        ]
