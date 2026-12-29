"""HTTPX-compatible Request class for eggfetch."""

from __future__ import annotations

import json as _json
import os
import stat
import typing
from collections.abc import AsyncIterable, Iterable, Mapping
from urllib.parse import urlencode

from eggfetch.compat.httpx._urls import URL, QueryParams, _param_value_to_str
from eggfetch.compat.httpx._headers import Headers
from eggfetch.compat.httpx._cookies import Cookies
from eggfetch.compat.httpx._exceptions import RequestNotRead, StreamConsumed
from eggfetch.compat.httpx._stream import (
    AsyncIteratorByteStream,
    ByteStream,
    IteratorByteStream,
)

if typing.TYPE_CHECKING:
    from typing import AsyncIterator, Iterator


def _peek_filelike_length(stream) -> int | None:
    try:
        fd = stream.fileno()
        metadata = os.fstat(fd)
        # Pipes/devices report a stat size without a reliable body length.
        if not stat.S_ISREG(metadata.st_mode):
            return None
        length = metadata.st_size
    except (AttributeError, OSError):
        try:
            offset = stream.tell()
            length = stream.seek(0, os.SEEK_END)
            stream.seek(offset)
        except (AttributeError, OSError):
            return None
    return length



def _request_chunk_to_bytes(chunk) -> bytes:
    if isinstance(chunk, bytes):
        return chunk
    if isinstance(chunk, (bytearray, memoryview)):
        return bytes(chunk)
    if isinstance(chunk, str):
        return chunk.encode("utf-8")
    return str(chunk).encode("utf-8")


class Request:
    """HTTPX-compatible Request object."""

    __slots__ = (
        "_method",
        "_url",
        "_headers",
        "_cookies",
        "_params",
        "_content",
        "_stream",
        "_extensions",
        "_http_version",
        "_is_stream_consumed",
        "_stream_consumed",
        "_files",
        "_multipart_data",
        "_explicit_cookie_header",
    )

    def __init__(
        self,
        method: str,
        url: URL | str,
        *,
        params=None,
        headers=None,
        cookies=None,
        content: bytes | None = None,
        data=None,
        files=None,
        json=None,
        stream=None,
        extensions: dict | None = None,
    ) -> None:
        # content, data, files, json are mutually exclusive, except data + files
        # (multipart); stream is exclusive with everything.
        has_content = content is not None
        has_json = json is not None
        has_data = data is not None
        has_files = files is not None
        has_stream = stream is not None

        if has_stream:
            if has_content or has_json or has_data or has_files:
                raise ValueError(
                    "stream= is mutually exclusive with content, data, files, and json."
                )
        elif has_content and has_json:
            raise ValueError(
                "content and json are mutually exclusive."
            )
        elif has_content and has_data:
            raise ValueError(
                "content and data are mutually exclusive."
            )
        elif has_content and has_files:
            raise ValueError(
                "content and files are mutually exclusive."
            )
        elif has_json and has_data:
            raise ValueError(
                "json and data are mutually exclusive."
            )
        elif has_json and has_files:
            raise ValueError(
                "json and files are mutually exclusive."
            )
        # data + files is allowed (multipart)

        self._method = method.upper()
        self._http_version = "HTTP/1.1"
        self._is_stream_consumed = False
        self._stream_consumed = False
        self._stream = None
        self._content: bytes | None = None
        self._files = None
        self._multipart_data = None
        self._headers = Headers(headers)
        self._explicit_cookie_header: str | None = self._headers.get("cookie")
        self._params = params if isinstance(params, QueryParams) else QueryParams(params)
        self._cookies = cookies if isinstance(cookies, Cookies) else Cookies(cookies)
        self._extensions: dict = dict(extensions) if extensions is not None else {}

        if params is None:
            self._url = URL(url) if not isinstance(url, URL) else url
        else:
            self._url = URL(url, params=params)

        if self._cookies:
            self._cookies.set_cookie_header(self)

        explicit_stream = stream is not None
        default_headers: dict[str, str] = {}

        if explicit_stream:
            self._stream = stream
        elif has_content:
            if isinstance(content, (bytes, bytearray)):
                self._content = bytes(content)
                if self._content:
                    default_headers["Content-Length"] = str(len(self._content))
                self._stream = ByteStream(self._content)
            elif isinstance(content, str):
                self._content = content.encode("utf-8")
                if self._content:
                    default_headers["Content-Length"] = str(len(self._content))
                self._stream = ByteStream(self._content)
            elif isinstance(content, Iterable) and not isinstance(content, Mapping):
                length = _peek_filelike_length(content)
                if length is None:
                    default_headers["Transfer-Encoding"] = "chunked"
                else:
                    default_headers["Content-Length"] = str(length)
                self._stream = IteratorByteStream(content)
                self._stream._eggfetch_known_length = length
            elif isinstance(content, AsyncIterable):
                default_headers["Transfer-Encoding"] = "chunked"
                self._stream = AsyncIteratorByteStream(content)
            else:
                raise TypeError(
                    f"Unexpected type for 'content', {type(content)!r}"
                )
        elif has_json:
            self._content = _json.dumps(
                json,
                separators=(",", ":"),
                ensure_ascii=False,
                allow_nan=False,
            ).encode("utf-8")
            default_headers["Content-Length"] = str(len(self._content))
            default_headers["Content-Type"] = "application/json"
            self._stream = ByteStream(self._content)
        elif has_data and has_files:
            self._files = files
            self._multipart_data = data
        elif has_data:
            if isinstance(data, Mapping):
                plain_data = []
                for key, value in data.items():
                    if isinstance(value, (list, tuple)):
                        plain_data.extend(
                            (_param_value_to_str(key), _param_value_to_str(item))
                            for item in value
                        )
                    else:
                        plain_data.append(
                            (_param_value_to_str(key), _param_value_to_str(value))
                        )
                self._content = urlencode(plain_data, doseq=True).encode("utf-8")
                if data:
                    default_headers["Content-Length"] = str(len(self._content))
                    default_headers["Content-Type"] = "application/x-www-form-urlencoded"
            elif isinstance(data, (list, tuple)):
                plain_data = [
                    (_param_value_to_str(key), _param_value_to_str(value))
                    for key, value in data
                ]
                self._content = urlencode(plain_data, doseq=True).encode("utf-8")
                if data:
                    default_headers["Content-Length"] = str(len(self._content))
                    default_headers["Content-Type"] = "application/x-www-form-urlencoded"
            elif isinstance(data, str):
                self._content = data.encode("utf-8")
                if self._content:
                    default_headers["Content-Length"] = str(len(self._content))
            elif isinstance(data, bytes):
                self._content = data
                if self._content:
                    default_headers["Content-Length"] = str(len(self._content))
            else:
                self._content = str(data).encode("utf-8")
                if self._content:
                    default_headers["Content-Length"] = str(len(self._content))
            self._stream = ByteStream(self._content)
        elif has_files:
            self._files = files
        else:
            self._content = b""
            self._stream = ByteStream(b"")

        if not explicit_stream:
            for name, value in default_headers.items():
                if name.lower() == "transfer-encoding" and "content-length" in self._headers:
                    continue
                self._headers.setdefault(name, value)

            auto_headers: list[tuple[str, str]] = []
            if self._url.host is not None and "host" not in self._headers:
                auto_headers.append(("Host", self._url.netloc.decode("ascii")))
            has_content_length = (
                "content-length" in self._headers or "transfer-encoding" in self._headers
            )
            if (
                not has_content_length
                and self._files is None
                and self._method in {"POST", "PUT", "PATCH"}
            ):
                auto_headers.append(("Content-Length", "0"))
            if auto_headers:
                self._headers = Headers(
                    [(name.encode("ascii"), value.encode("ascii")) for name, value in auto_headers]
                    + self._headers.raw
                )

    @staticmethod
    def _encode_files(files, data=None) -> bytes:
        """Encode files (and optional data fields) as multipart/form-data.

        Supports HTTPX file tuple forms:
        - file object or bytes
        - (filename, fileobj)
        - (filename, fileobj, content_type)
        - (filename, fileobj, content_type, headers)
        """
        boundary = "----eggfetchboundary"
        parts: list[bytes] = []

        # Encode data fields first (if any)
        if data is not None:
            if isinstance(data, dict):
                items = list(data.items())
            elif isinstance(data, (list, tuple)):
                items = data
            else:
                items = []
            for key, value in items:
                if isinstance(value, (list, tuple)):
                    for v in value:
                        parts.append(
                            (
                                f"--{boundary}\r\n"
                                f'Content-Disposition: form-data; name="{key}"\r\n\r\n'
                            ).encode("utf-8")
                            + (
                                v.encode("utf-8") if isinstance(v, str) else str(v).encode("utf-8")
                            )
                            + b"\r\n"
                        )
                else:
                    parts.append(
                        (
                            f"--{boundary}\r\n"
                            f'Content-Disposition: form-data; name="{key}"\r\n\r\n'
                        ).encode("utf-8")
                        + (
                            value.encode("utf-8")
                            if isinstance(value, str)
                            else str(value).encode("utf-8")
                        )
                        + b"\r\n"
                    )

        # Encode files
        if isinstance(files, dict):
            file_items = list(files.items())
        elif isinstance(files, (list, tuple)):
            file_items = list(files)
        else:
            file_items = [("file", files)]

        for field_name, file_spec in file_items:
            file_headers: dict[str, str] = {}

            if isinstance(file_spec, tuple):
                if len(file_spec) >= 4:
                    filename, fileobj, content_type, file_h = (
                        file_spec[0],
                        file_spec[1],
                        file_spec[2],
                        file_spec[3],
                    )
                    if isinstance(file_h, dict):
                        file_headers = file_h
                elif len(file_spec) == 3:
                    filename, fileobj, content_type = file_spec
                elif len(file_spec) == 2:
                    filename, fileobj = file_spec
                    content_type = "application/octet-stream"
                else:
                    filename = file_spec[0] if file_spec else "file"
                    fileobj = file_spec[1] if len(file_spec) > 1 else b""
                    content_type = "application/octet-stream"
            else:
                filename = str(field_name)
                fileobj = file_spec
                content_type = "application/octet-stream"

            if isinstance(fileobj, (bytes, bytearray)):
                body = bytes(fileobj)
            elif isinstance(fileobj, str):
                body = fileobj.encode("utf-8")
            elif hasattr(fileobj, "read"):
                body = fileobj.read()
                if isinstance(body, str):
                    body = body.encode("utf-8")
            else:
                body = str(fileobj).encode("utf-8")

            # Build part header
            header_lines = [
                f"--{boundary}\r\n",
                f'Content-Disposition: form-data; name="{field_name}"',
            ]
            if filename:
                header_lines[1] += f'; filename="{filename}"'
            header_lines[1] += "\r\n"
            header_lines.append(f"Content-Type: {content_type}\r\n")
            for hk, hv in file_headers.items():
                header_lines.append(f"{hk}: {hv}\r\n")
            header_lines.append("\r\n")

            part = "".join(header_lines).encode("utf-8") + body + b"\r\n"
            parts.append(part)

        parts.append(f"--{boundary}--\r\n".encode("utf-8"))
        return b"".join(parts)

    @property
    def method(self) -> str:
        return self._method

    @method.setter
    def method(self, value: str) -> None:
        self._method = value

    @property
    def url(self) -> URL:
        return self._url

    @url.setter
    def url(self, value: URL | str) -> None:
        self._url = URL(value) if not isinstance(value, URL) else value

    @property
    def headers(self) -> Headers:
        return self._headers

    @headers.setter
    def headers(self, value) -> None:
        self._headers = value if isinstance(value, Headers) else Headers(value)

    @property
    def cookies(self) -> Cookies:
        return self._cookies

    @property
    def params(self) -> QueryParams:
        return self._params

    @property
    def content(self) -> bytes:
        if self._content is None and self._stream is not None:
            raise RequestNotRead()
        return self._content or b""

    @property
    def stream(self):
        return self._stream

    @stream.setter
    def stream(self, value) -> None:
        self._stream = value

    @property
    def files(self):
        return self._files

    @property
    def extensions(self) -> dict:
        return self._extensions

    @extensions.setter
    def extensions(self, value: dict) -> None:
        self._extensions = value if value is not None else {}

    @property
    def is_stream_consumed(self) -> bool:
        return self._is_stream_consumed

    @property
    def http_version(self) -> str:
        return self._http_version

    @http_version.setter
    def http_version(self, value: str) -> None:
        self._http_version = value

    def read(self) -> bytes:
        if self._stream is not None and self._content is None:
            if self._stream_consumed:
                raise StreamConsumed()
            chunks: list[bytes] = []
            for chunk in self._stream:
                chunks.append(_request_chunk_to_bytes(chunk))
            self._content = b"".join(chunks)
            self._is_stream_consumed = True
            self._stream_consumed = True
            self._stream = ByteStream(self._content)
        if self._content is None:
            return b""
        return self._content

    async def aread(self) -> bytes:
        if self._stream is not None and self._content is None:
            if self._stream_consumed:
                raise StreamConsumed()
            chunks: list[bytes] = []
            if hasattr(self._stream, "__aiter__"):
                async for chunk in self._stream:  # type: ignore[union-attr]
                    chunks.append(_request_chunk_to_bytes(chunk))
            else:
                for chunk in self._stream:
                    chunks.append(_request_chunk_to_bytes(chunk))
            self._content = b"".join(chunks)
            self._is_stream_consumed = True
            self._stream_consumed = True
            self._stream = ByteStream(self._content)
        if self._content is None:
            return b""
        return self._content

    def __repr__(self) -> str:
        return f"<Request({self._method!r}, {str(self._url)!r})>"
