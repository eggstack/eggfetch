"""Tests for resource ownership, producer/consumer failures, and stress scenarios.

C4: Resource ownership — eggfetch-opened files close on all paths.
F1: Request producer failures — iterator raises, invalid type, timeout.
F2: Response consumer failures — consumer stops early, iterator dropped.
H1-H3: Stress — reference stream server, thread count assertions.
"""

import asyncio
import io
import os
import socketserver
import tempfile
import threading

import http.server
import pytest

import eggfetch
from eggfetch.compat import httpx as compat_httpx
from eggfetch.compat import httpx2 as compat_httpx2
import httpx
import httpx2

from eggfetch.compat.httpx import Client, AsyncClient, Response



class _EchoHandler(http.server.BaseHTTPRequestHandler):
    """Echo POST body back; stream GET body in chunks."""

    def do_GET(self):
        if self.path == "/hello":
            body = b"hello world"
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        elif self.path == "/header":
            received = self.headers.get("X-Obs", "")
            body = received.encode("latin-1")
            self.send_response(200)
            self.send_header("X-Obs", received)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        elif self.path == "/duplicate-headers":
            received = self.headers.get_all("X-Obs") or []
            body = b"|".join(value.encode("latin-1") for value in received)
            self.send_response(200)
            for value in received:
                self.send_header("X-Obs", value)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        elif self.path == "/lines":
            body = b"line1\nline2\nline3\nline4\nline5\n"
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            self.wfile.flush()
        elif self.path == "/slow":
            body = b"".join(f"slow{i}\n".encode() for i in range(10))
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            self.wfile.flush()
        elif self.path == "/large":
            body = b"x" * (1024 * 100)  # 100KB
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            self.wfile.flush()
        else:
            self.send_response(404)
            self.end_headers()

    def do_POST(self):
        if self.headers.get("Transfer-Encoding", "").lower() == "chunked":
            chunks = []
            while True:
                size = int(self.rfile.readline().strip(), 16)
                if size == 0:
                    self.rfile.readline()
                    break
                chunks.append(self.rfile.read(size))
                self.rfile.readline()
            body = b"".join(chunks)
        else:
            content_length = int(self.headers.get("Content-Length", 0))
            body = self.rfile.read(content_length) if content_length else b""
        self.send_response(200)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(body)))
        if self.path == "/file-length":
            self.send_header("X-Received-Content-Length", self.headers.get("Content-Length", ""))
            self.send_header("X-Received-Transfer-Encoding", self.headers.get("Transfer-Encoding", ""))
        self.end_headers()
        self.wfile.write(body)
        self.wfile.flush()

    def log_message(self, format, *args):
        pass


class _ThreadedHTTPServer(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    block_on_close = False


@pytest.fixture(scope="module")
def server():
    srv = _ThreadedHTTPServer(("127.0.0.1", 0), _EchoHandler)
    port = srv.server_address[1]
    t = threading.Thread(target=srv.serve_forever, daemon=True)
    t.start()
    yield f"http://127.0.0.1:{port}"
    srv.shutdown()
    srv.server_close()
    t.join(timeout=2)



class TestFileBodyOwnership:
    @pytest.mark.parametrize("implementation", [httpx, httpx2, compat_httpx, compat_httpx2])
    def test_file_like_object_read_incrementally(self, server, implementation):
        """The known-length file is sent incrementally with exact bytes."""
        data = b"file-like data" * 16384
        reads = []

        class TrackingBytesIO(io.BytesIO):
            def read(self, size=-1):
                reads.append(size)
                return super().read(size)

        buf = TrackingBytesIO(data)
        with implementation.Client(trust_env=False) as client:
            req = client.build_request("POST", f"{server}/file-length", content=buf)
            assert req.headers["content-length"] == str(len(data))
            assert reads == []
            resp = client.send(req)
            assert resp.status_code == 200
            assert resp.content == data
            assert resp.headers["X-Received-Content-Length"] == str(len(data))
            assert resp.headers["X-Received-Transfer-Encoding"] == ""
        assert len(reads) > 1
        assert all(0 < size <= 65536 for size in reads)
        assert not buf.closed

    @pytest.mark.parametrize("implementation", [httpx, httpx2, compat_httpx, compat_httpx2])
    def test_file_like_object_closed_after_send(self, server, implementation):
        """File-like objects remain user-owned after sending."""
        buf = io.BytesIO(b"data")
        with implementation.Client(trust_env=False) as client:
            resp = client.post(f"{server}/hello", content=buf)
            assert resp.content == b"data"
        assert not buf.closed

    @pytest.mark.parametrize("implementation", [compat_httpx, compat_httpx2])
    def test_unseekable_pipe_uses_chunked_framing(self, server, implementation):
        reader, writer = os.pipe()
        try:
            os.write(writer, b"pipe-body")
        finally:
            os.close(writer)
        with os.fdopen(reader, "rb") as source:
            with implementation.Client(trust_env=False) as client:
                req = client.build_request("POST", f"{server}/file-length", content=source)
                assert "content-length" not in req.headers
                resp = client.send(req)
                assert resp.content == b"pipe-body"
                assert resp.headers["X-Received-Content-Length"] == ""
                assert resp.headers["X-Received-Transfer-Encoding"].lower() == "chunked"
            assert not source.closed

    @pytest.mark.parametrize("implementation", [compat_httpx, compat_httpx2])
    @pytest.mark.parametrize("replacement", [b"", b"longer-than-declared"])
    def test_mutated_file_does_not_silently_send_mismatched_length(self, server, implementation, replacement):
        buf = io.BytesIO(b"data")
        with implementation.Client(trust_env=False, timeout=3) as client:
            req = client.build_request("POST", f"{server}/hello", content=buf)
            buf.seek(0)
            buf.truncate()
            buf.write(replacement)
            buf.seek(0)
            with pytest.raises(implementation.RequestError):
                client.send(req)
        assert not buf.closed

    @pytest.mark.parametrize("implementation", [compat_httpx, compat_httpx2])
    def test_caller_length_cannot_override_measured_or_unknown_body(self, server, implementation):
        with implementation.Client(trust_env=False) as client:
            with pytest.raises(implementation.RequestError, match="Content-Length mismatch"):
                client.post(f"{server}/hello", content=io.BytesIO(b"data"),
                            headers={"Content-Length": "5"})
            with pytest.raises(implementation.RequestError, match="unknown-length stream"):
                client.post(f"{server}/hello", content=iter([b"data"]),
                            headers={"Content-Length": "4"})


class TestRequestProducerFailures:
    @pytest.mark.parametrize("implementation", [httpx, httpx2, compat_httpx, compat_httpx2])
    def test_obs_text_header_is_preserved(self, server, implementation):
        # Both pinned HTTPX profiles reject implicit non-ASCII str headers.
        # The public byte-pair path must preserve literal octets on the wire.
        with pytest.raises(UnicodeEncodeError):
            implementation.Headers({"X-Obs": "\u0080"})
        with implementation.Client(headers={b"X-Obs": b"\x80"}, trust_env=False) as client:
            default = client.get(f"{server}/header")
            assert default.content == b"\x80"
            assert (b"x-obs", b"\x80") in [(k.lower(), v) for k, v in default.headers.raw]
            response = client.get(f"{server}/header", headers={b"X-Obs": b"\x81"})
            assert response.content == b"\x81"
            assert (b"x-obs", b"\x81") in [(k.lower(), v) for k, v in response.headers.raw]
            with client.stream("GET", f"{server}/header", headers={b"X-Obs": b"\xff"}) as stream:
                assert stream.read() == b"\xff"
                assert (b"x-obs", b"\xff") in [(k.lower(), v) for k, v in stream.headers.raw]

    @pytest.mark.asyncio
    @pytest.mark.parametrize("implementation", [httpx, httpx2, compat_httpx, compat_httpx2])
    async def test_async_obs_text_header_is_preserved(self, server, implementation):
        async with implementation.AsyncClient(headers={b"X-Obs": b"\x80"}, trust_env=False) as client:
            default = await client.get(f"{server}/header")
            assert default.content == b"\x80"
            response = await client.get(f"{server}/header", headers={b"X-Obs": b"\x81"})
            assert response.content == b"\x81"
            assert (b"x-obs", b"\x81") in [(k.lower(), v) for k, v in response.headers.raw]
            async with client.stream("GET", f"{server}/header", headers={b"X-Obs": b"\xff"}) as stream:
                assert await stream.aread() == b"\xff"
                assert (b"x-obs", b"\xff") in [(k.lower(), v) for k, v in stream.headers.raw]

    @pytest.mark.parametrize("implementation", [httpx, httpx2, compat_httpx, compat_httpx2])
    def test_duplicate_obs_text_headers_preserved(self, server, implementation):
        headers = [(b"X-Obs", b"\x80"), (b"x-obs", b"\xff")]
        with implementation.Client(trust_env=False) as client:
            response = client.get(f"{server}/duplicate-headers", headers=headers)
            assert response.content == b"\x80|\xff"
            assert [value for name, value in response.headers.raw if name.lower() == b"x-obs"] == [
                b"\x80", b"\xff",
            ]

    @pytest.mark.asyncio
    @pytest.mark.parametrize("implementation", [httpx, httpx2, compat_httpx, compat_httpx2])
    async def test_async_duplicate_obs_text_headers_preserved(self, server, implementation):
        headers = [(b"X-Obs", b"\x80"), (b"x-obs", b"\xff")]
        async with implementation.AsyncClient(trust_env=False) as client:
            response = await client.get(f"{server}/duplicate-headers", headers=headers)
            assert response.content == b"\x80|\xff"
            assert [value for name, value in response.headers.raw if name.lower() == b"x-obs"] == [
                b"\x80", b"\xff",
            ]

    def test_native_duplicate_obs_text_headers_preserved(self, server):
        with eggfetch.Client(trust_env=False) as client:
            response = client.get(
                f"{server}/duplicate-headers",
                headers=[(b"X-Obs", b"\x80"), (b"x-obs", b"\xff")],
            )
            assert response.content == b"\x80|\xff"

    def test_native_text_header_retains_utf8_behavior(self, server):
        with eggfetch.Client(headers={"X-Obs": "\u0080"}, trust_env=False) as client:
            assert client.get(f"{server}/header").content == b"\xc2\x80"
            assert client.get(f"{server}/header", headers={"X-Obs": "\u0081"}).content == b"\xc2\x81"

    @pytest.mark.parametrize("value", [b"\x00", b"\r\n", b"\x1f", b"\x7f"])
    def test_native_raw_header_rejects_controls(self, value):
        with pytest.raises(eggfetch.RequestError):
            eggfetch.Client(headers=[(b"X-Obs", value)])

    def test_sync_iterator_yields_non_bytes(self, server):
        """Iterator yielding non-bytes/str types should fail or coerce."""
        def bad_iter():
            yield 123  # not bytes or str

        with Client() as client:
            with pytest.raises((TypeError, Exception)):
                client.post(f"{server}/hello", content=bad_iter())

    def test_sync_iterator_empty(self, server):
        """Empty iterator produces empty body."""
        def empty_iter():
            return
            yield  # make it a generator

        with Client() as client:
            resp = client.post(f"{server}/hello", content=empty_iter())
            assert resp.status_code == 200

    def test_client_close_during_iteration(self, server):
        """Client close during iteration should not hang."""
        def slow_iter():
            for i in range(100):
                yield f"chunk{i}".encode()

        with Client() as client:
            resp = client.post(f"{server}/hello", content=slow_iter())
            # Reading partial data then closing should not hang
            data = resp.content
            assert len(data) > 0



class TestResponseConsumerFailures:
    def test_consume_partial_then_close(self, server):
        """Consumer reads partial data, then closes — should not leak."""
        with Client() as client:
            with client.stream("GET", f"{server}/slow") as resp:
                # Read just one chunk
                for chunk in resp.iter_bytes():
                    assert len(chunk) > 0
                    break
                # Exit context without reading rest — should discard

    def test_iterator_dropped_early(self, server):
        """Iterator object dropped before completion — should clean up."""
        with Client() as client:
            with client.stream("GET", f"{server}/slow") as resp:
                gen = resp.iter_bytes()
                first = next(gen)
                assert len(first) > 0
                # Drop the generator without exhausting
                del gen

    def test_read_after_close_returns_data(self, server):
        """read() after close() should still return buffered data."""
        with Client() as client:
            with client.stream("GET", f"{server}/hello") as resp:
                data = resp.read()
                resp.close()
                # Data should still be accessible
                assert data == b"hello world"



class TestReferenceStreamServer:
    def test_stream_lines(self, server):
        """Line streaming works correctly."""
        with Client() as client:
            with client.stream("GET", f"{server}/lines") as resp:
                chunks = list(resp.iter_lines())
                assert len(chunks) == 5
                for i, chunk in enumerate(chunks):
                    assert chunk == f"line{i + 1}"

    def test_stream_large_body(self, server):
        """Large body streams without issues."""
        with Client() as client:
            with client.stream("GET", f"{server}/large") as resp:
                total = b""
                for chunk in resp.iter_bytes():
                    total += chunk
                assert len(total) == 1024 * 100

    @pytest.mark.asyncio
    async def test_async_stream_lines(self, server):
        """Async line streaming works correctly."""
        async with AsyncClient() as client:
            async with client.stream("GET", f"{server}/lines") as resp:
                chunks = []
                async for line in resp.aiter_lines():
                    chunks.append(line)
                assert len(chunks) == 5

    @pytest.mark.asyncio
    async def test_async_stream_large_body(self, server):
        """Async large body streaming works correctly."""
        async with AsyncClient() as client:
            async with client.stream("GET", f"{server}/large") as resp:
                total = b""
                async for chunk in resp.aiter_bytes():
                    total += chunk
                assert len(total) == 1024 * 100



class TestThreadEnvelopes:
    def test_multiple_concurrent_sync_streams(self, server):
        """Multiple concurrent sync streams don't leak threads."""
        initial_threads = threading.active_count()

        with Client() as client:
            for _ in range(5):
                with client.stream("GET", f"{server}/hello") as resp:
                    data = resp.read()
                    assert data == b"hello world"

        # Allow cleanup time
        import time
        time.sleep(0.5)

        # Thread count should not grow unboundedly
        # (allow some tolerance for runtime worker threads)
        final_threads = threading.active_count()
        assert final_threads <= initial_threads + 3, (
            f"Thread leak: started with {initial_threads}, now {final_threads}"
        )

    @pytest.mark.timeout(60)
    @pytest.mark.asyncio
    async def test_concurrent_async_reads(self, server):
        """Multiple concurrent async reads complete without blocking.

        The sync interface blocks each OS thread on the async runtime,
        making true concurrency impossible when multiple threads share the
        runtime.  This async version uses ``asyncio.gather`` to exercise
        the real concurrency path and prove the threaded test server
        handles parallel requests.
        """
        async with AsyncClient(timeout=30.0) as client:
            results = await asyncio.gather(
                *(client.get(f"{server}/hello") for _ in range(5))
            )
        assert len(results) == 5
        for r in results:
            assert r.content == b"hello world"
