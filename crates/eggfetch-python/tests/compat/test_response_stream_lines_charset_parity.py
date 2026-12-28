"""Response.stream, line decoder, and charset parser parity tests."""

import pytest

from eggfetch.compat.httpx import Response
from eggfetch.compat.httpx._stream import ByteStream


def test_buffered_response_exposes_byte_stream():
    resp = Response(200, content=b"abc")
    assert isinstance(resp.stream, ByteStream)
    assert list(resp.stream) == [b"abc"]
    assert resp.stream._is_closed is True
    assert resp.content == b"abc"
    assert resp.is_closed is True
    resp.close()
    assert resp.content == b"abc"


def test_streaming_response_keeps_same_stream_object_after_read():
    stream = ByteStream(b"streamed")
    resp = Response(200, stream=stream)
    assert resp.stream is stream
    assert resp.is_closed is False
    assert resp.read() == b"streamed"
    assert resp.stream is stream
    assert resp.is_closed is True
    assert stream._is_closed is True


def test_streaming_response_keeps_same_stream_object_after_close():
    stream = ByteStream(b"unread")
    resp = Response(200, stream=stream)
    resp.close()
    assert resp.stream is stream
    assert resp.is_closed is True
    assert stream._is_closed is True


@pytest.mark.asyncio
async def test_async_streaming_response_keeps_same_stream_object_after_read():
    stream = ByteStream(b"async-body")
    resp = Response(200, stream=stream)
    assert resp.stream is stream
    assert resp.is_closed is False
    assert await resp.aread() == b"async-body"
    assert resp.stream is stream
    assert resp.is_closed is True
    assert stream._is_closed is True


def test_iter_lines_handles_all_newline_variants():
    text = "a\rb\nc\x0bd\x0ce\x1cf\x1dg\x1eh\x85i\u2028j\u2029k"
    resp = Response(200, text=text)
    assert list(resp.iter_lines()) == list("abcdefghijk")


def test_iter_lines_trailing_cr_and_chunk_boundaries():
    stream = iter([b"a\r", b"\nb\n", b"c"])
    resp = Response(200, stream=stream)
    assert list(resp.iter_lines()) == ["a", "b", "c"]


def test_iter_lines_flushes_final_unterminated_line():
    assert list(Response(200, text="line1\nlast").iter_lines()) == [
        "line1",
        "last",
    ]
    assert list(Response(200, text="a\rb").iter_lines()) == ["a", "b"]
    assert list(Response(200, text="a\r").iter_lines()) == ["a"]


@pytest.mark.asyncio
async def test_aiter_lines_handles_newlines_and_chunks():
    resp = Response(200, stream=ByteStream(b"a\rb\nlast"))
    lines = [line async for line in resp.aiter_lines()]
    assert lines == ["a", "b", "last"]


@pytest.mark.parametrize(
    ("content_type", "expected"),
    [
        ("text/plain; charset = utf-8", "utf-8"),
        ('text/plain; charset="utf-8"', "utf-8"),
        ('text/html; charset = "ISO-8859-1"', "iso-8859-1"),
        ("text/plain; charset=", ""),
        ('text/plain; charset=""', ""),
        ("text/plain", None),
        ("text/plain; foo=bar; charset=iso-8859-1", "iso-8859-1"),
        ("text/plain; CHARSET=UTF-8", "utf-8"),
        ("application/json; charset=utf-8", "utf-8"),
    ],
)
def test_charset_encoding_parsing(content_type, expected):
    resp = Response(200, headers={"content-type": content_type})
    assert resp.charset_encoding == expected


def test_charset_encoding_absent_header_is_none():
    assert Response(200).charset_encoding is None
