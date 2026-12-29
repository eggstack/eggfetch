"""HTTPX-compatible stream base classes for eggfetch."""

from __future__ import annotations

import inspect
import typing

from eggfetch.compat.httpx._exceptions import StreamConsumed

if typing.TYPE_CHECKING:
    from typing import AsyncIterator, Iterator


def _chunk_to_bytes(chunk):
    if isinstance(chunk, str):
        return chunk.encode("utf-8")
    if isinstance(chunk, (bytearray, memoryview)):
        return bytes(chunk)
    return chunk


class SyncByteStream:
    def __init__(self, *args, **kwargs):
        pass

    def close(self) -> None:
        pass


class AsyncByteStream:
    def __init__(self, *args, **kwargs):
        pass

    async def aclose(self) -> None:
        pass


class ByteStream(AsyncByteStream, SyncByteStream):
    def __init__(self, stream: bytes) -> None:
        self._content = stream
        self._is_closed = False

    def __iter__(self) -> Iterator[bytes]:
        yield self._content

    async def __aiter__(self) -> AsyncIterator[bytes]:
        yield self._content

    def close(self) -> None:
        self._is_closed = True

    async def aclose(self) -> None:
        self._is_closed = True

    def __enter__(self) -> ByteStream:
        return self

    def __exit__(self, *args) -> None:
        self.close()

    async def __aenter__(self) -> ByteStream:
        return self

    async def __aexit__(self, *args) -> None:
        await self.aclose()


class IteratorByteStream(SyncByteStream):
    CHUNK_SIZE = 65_536

    def __init__(self, stream) -> None:
        self._stream = stream
        self._is_stream_consumed = False
        self._is_generator = inspect.isgenerator(stream)
        # Private bridge metadata for a seekable source whose length was
        # established during Request construction. Not an arbitrary header.
        self._eggfetch_known_length: int | None = None

    def __iter__(self) -> Iterator[bytes]:
        if self._is_stream_consumed and self._is_generator:
            raise StreamConsumed()
        self._is_stream_consumed = True
        if hasattr(self._stream, "read"):
            while True:
                chunk = self._stream.read(self.CHUNK_SIZE)
                if not chunk:
                    break
                yield _chunk_to_bytes(chunk)
        else:
            for part in self._stream:
                yield _chunk_to_bytes(part)


class AsyncIteratorByteStream(AsyncByteStream):
    CHUNK_SIZE = 65_536

    def __init__(self, stream) -> None:
        self._stream = stream
        self._is_stream_consumed = False
        self._is_generator = inspect.isasyncgen(stream)

    async def __aiter__(self) -> AsyncIterator[bytes]:
        if self._is_stream_consumed and self._is_generator:
            raise StreamConsumed()
        self._is_stream_consumed = True
        if hasattr(self._stream, "aread"):
            while True:
                chunk = await self._stream.aread(self.CHUNK_SIZE)
                if not chunk:
                    break
                yield _chunk_to_bytes(chunk)
        else:
            async for part in self._stream:
                yield _chunk_to_bytes(part)
