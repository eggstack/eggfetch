import asyncio, runpy, ssl, tempfile, sys, time, subprocess, faulthandler
faulthandler.dump_traceback_later(30, repeat=True)
from pathlib import Path
import eggfetch
from aioquic.asyncio import QuicConnectionProtocol, serve
from aioquic.h3.connection import H3_ALPN, H3Connection
from aioquic.h3.events import HeadersReceived, DataReceived
from aioquic.quic.configuration import QuicConfiguration
from aioquic.quic.events import ProtocolNegotiated
certs = runpy.run_path("scripts/qualify-http3-artifacts.py")["certs"]
mode, cli = sys.argv[1:]
h3_seen, tcp_seen = [], []
class Peer(QuicConnectionProtocol):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.h3 = None
        self.posts = {}
    def quic_event_received(self, event):
        if isinstance(event, ProtocolNegotiated):
            assert event.alpn_protocol == "h3"
            self.h3 = H3Connection(self._quic)
        if not self.h3:
            return
        for item in self.h3.handle_event(event):
            if isinstance(item, HeadersReceived):
                headers = dict(item.headers)
                method = headers[b":method"]
                path = headers[b":path"]
                if method == b"POST":
                    assert path == b"/commit", path
                    print("POST headers", item.stream_id, path, "ended", item.stream_ended, flush=True)
                    self.posts[item.stream_id] = (path, bytearray())
                    continue
                assert method == b"GET"
                h3_seen.append((method, path))
                self.h3.send_headers(item.stream_id, [(b":status", b"200"), (b"content-length", b"2")])
                self.h3.send_data(item.stream_id, b"h3", end_stream=True)
                self.transmit()
            elif isinstance(item, DataReceived) and item.stream_id in self.posts:
                path, data = self.posts[item.stream_id]
                data.extend(item.data)
                print("POST data", item.stream_id, len(item.data), "ended", item.stream_ended, flush=True)
                assert b"exactly once".startswith(data), data
                # The operation is committed after receiving the exact
                # complete expected application bytes, independent of
                # whether aioquic reports FIN in the same event.
                if data == b"exactly once":
                    del self.posts[item.stream_id]
                    h3_seen.append((b"POST", path))
                    self.close(error_code=0x102, reason_phrase="committed then closed")
                    self.transmit()
                elif item.stream_ended:
                    raise AssertionError(("truncated POST body", data))
class Hole(asyncio.DatagramProtocol):
    count = 0
    def datagram_received(self, data, addr):
        self.count += 1
async def main():
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        certs(root)
        ca = str(root / "ca.pem")
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(root / "leaf.pem", root / "leaf.key")
        tls.set_alpn_protocols(["h2", "http/1.1"])
        conf = QuicConfiguration(is_client=False, alpn_protocols=H3_ALPN)
        conf.load_cert_chain(str(root / "leaf.pem"), str(root / "leaf.key"))
        peer = await serve("127.0.0.1", 0, configuration=conf, create_protocol=Peer)
        h3_port = peer._transport.get_extra_info("sockname")[1]
        blackhole = Hole()
        udp, _ = await asyncio.get_running_loop().create_datagram_endpoint(lambda: blackhole, local_addr=("127.0.0.1", 0))
        hole_port = udp.get_extra_info("sockname")[1]
        accepted = []
        async def tcp(reader, writer):
            drained = False
            try:
                selected = writer.get_extra_info("ssl_object").selected_alpn_protocol()
                print("TCP selected ALPN", repr(selected), flush=True)
                # Standard hyper-rustls H1-only clears ALPN and may
                # negotiate None; H2-first offer still rejects h2.
                assert selected in (None, "http/1.1"), ("unexpected ALPN", selected)
                raw = await reader.readuntil(b"\r\n\r\n")
                method, path, version = raw.split(b"\r\n")[0].split()
                assert version == b"HTTP/1.1", (selected, version)
                print("TCP wire", path, version, "ALPN", repr(selected), flush=True)
                tcp_seen.append((method,path))
                port = hole_port if path.startswith(b"/hole") else h3_port
                reply = f'HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\nAlt-Svc: h3="127.0.0.1:{port}"; ma=60\r\n\r\n'.encode() + b"h1"
                writer.write(reply)
                await writer.drain()
                drained = True
            finally:
                writer.close()
                try:
                    await asyncio.wait_for(writer.wait_closed(), 5)
                except (ConnectionResetError, ConnectionAbortedError) as exc:
                    if not drained:
                        raise
                    print("Peer closed after response drain", repr(exc), flush=True)
        def accept(reader, writer):
            task = asyncio.create_task(tcp(reader, writer))
            accepted.append((task, writer))
        server = await asyncio.start_server(accept, "127.0.0.1", 0, ssl=tls, ssl_shutdown_timeout=3)
        base = f"https://localhost:{server.sockets[0].getsockname()[1]}"
        try:
            if mode == "optout":
                # Two invocations have no shared Alt-Svc cache, even after
                # cold HTTPS authenticates an H3 advertisement.
                for path in ("/cli1", "/cli2"):
                    p = await asyncio.to_thread(subprocess.run, [cli, "--cacert", ca, "--include", base+path], capture_output=True, text=True, timeout=15)
                    assert p.returncode == 0 and p.stdout.strip() == "h1" and "HTTP/1.1 200" in p.stderr, (p.returncode, p.stdout, p.stderr)
            options = dict(verify=ca, trust_env=False, timeout=eggfetch.Timeout(8, connect=0.4, total=8))
            if mode == "optout":
                options.update(http3=False)
            def sync_case():
                with eggfetch.Client(**options) as c:
                    for name, expected in (("cold", "h1"), ("learned", "h3" if mode == "candidate" else "h1")):
                        r = c.get(base + "/sync-" + name)
                        assert r.text == expected and r.http_version == ("HTTP/3" if expected == "h3" else "HTTP/1.1"), (r.text,r.http_version)
            await asyncio.to_thread(sync_case)
            async with eggfetch.AsyncClient(**options) as c:
                for name, expected in (("cold", "h1"), ("learned", "h3" if mode == "candidate" else "h1")):
                    r = await c.get(base + "/async-" + name)
                    assert r.text == expected and r.http_version == ("HTTP/3" if expected == "h3" else "HTTP/1.1")
                if mode == "candidate":
                    try:
                        await c.post(base + "/commit", content=b"exactly once")
                    except eggfetch.EggfetchError as exc:
                        print("POST client failure", type(exc).__name__, str(exc), "TCP", tcp_seen, "H3", h3_seen, flush=True)
                        assert isinstance(exc, eggfetch.H3Error), (type(exc).__name__, str(exc))
                    else:
                        raise AssertionError("committed POST unexpectedly succeeded")
                    assert h3_seen.count((b"POST", b"/commit")) == 1, h3_seen
                    assert (b"POST",b"/commit") not in tcp_seen, tcp_seen
            async with eggfetch.AsyncClient(**options) as c:
                r = await c.get(base + "/hole-cold")
                assert r.text == "h1" and blackhole.count == 0
                start = time.monotonic()
                r = await c.get(base + "/hole-learned")
                assert r.text == "h1" and r.http_version == "HTTP/1.1"
                assert time.monotonic() - start < 8
                assert (blackhole.count > 0) == (mode == "candidate"), blackhole.count
            expected = [(b"GET", b"/sync-learned"), (b"GET", b"/async-learned"), (b"POST", b"/commit")] if mode == "candidate" else []
            assert h3_seen == expected, h3_seen
            print(mode, "TCP", tcp_seen, "H3", h3_seen, "blackhole", blackhole.count, flush=True)
            if mode == "optout":
                from eggfetch.compat import httpx, httpx2
                for facade in (httpx, httpx2):
                    def facade_sync():
                        with facade.Client(verify=ca, trust_env=False) as c:
                            for _ in range(2):
                                r = c.get(base + "/facade-sync")
                                assert r.text == "h1" and r.http_version == "HTTP/1.1"
                    await asyncio.to_thread(facade_sync)
                    async with facade.AsyncClient(verify=ca, trust_env=False) as c:
                        for _ in range(2):
                            r = await c.get(base + "/facade-async")
                            assert r.text == "h1" and r.http_version == "HTTP/1.1"
                assert not h3_seen and blackhole.count == 0
                print("Both installed compatibility facades preserved H1", flush=True)
        finally:
            print("TEARDOWN start", len(accepted), flush=True)
            server.close()
            try:
                await asyncio.wait_for(server.wait_closed(), 10)
                # Server stopped accepting and all transport closes completed.
                # Inspect every accepted handler, independent of callback timing.
                results = await asyncio.wait_for(
                    asyncio.gather(*(task for task, _ in accepted), return_exceptions=True), 10)
                assert all(result is None for result in results), results
                assert all(task.done() and not task.cancelled() and writer.is_closing()
                           for task, writer in accepted)
                print("TEARDOWN TCP handlers drained", len(accepted), flush=True)
            finally:
                for task, writer in accepted:
                    if not task.done():
                        writer.transport.abort()
                udp.close()
                peer.close()
                await asyncio.sleep(0)
                print("TEARDOWN UDP and QUIC peer closed", flush=True)
if sys.platform == "win32":
    # Windows Proactor SSL close callbacks can raise before resolving the
    # stream close waiter. The fixture needs only loopback TCP/UDP and
    # does not need asynchronous subprocess support (uses to_thread).
    print("Fixture Windows selector event loop", flush=True)
    with asyncio.Runner(loop_factory=asyncio.SelectorEventLoop) as runner:
        runner.run(main())
else:
    asyncio.run(main())
print("FIXTURE main and event loop shutdown completed", flush=True)
faulthandler.cancel_dump_traceback_later()

